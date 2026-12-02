// 多线程高并发媒体解复用与音视频管线协调器
// 视频解码与关键帧跳转见 `video_pipeline.rs`，音频按需解码与时钟对齐见 `audio_pipeline.rs`
use crate::audio::{AudioDecoder, AudioPlayer};
use crate::config::{Config, HwdecMode};
use crate::core::audio_pipeline::{self, AudioCmd};
use crate::core::decoder::VideoDecoder;
use crate::core::demuxer::{Demuxer, StreamKind};
use crate::core::video_pipeline::{self, SendVideoParams, VideoCmd};
use crate::error::{Result, VtplayError};
use crate::render::buffer::RgbFrame;
use ffmpeg_next::Packet;
use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// 解复用线程控制指令
#[derive(Debug, Clone, Copy)]
enum DemuxCmd {
    Seek(f64, u64),
    Stop,
}

/// 工业级多线程音视频处理管线协调器
pub struct PlaybackPipeline {
    duration_secs: f64,
    source_w: u32,
    source_h: u32,
    decode_label: Arc<Mutex<String>>,
    audio_player: Option<Arc<AudioPlayer>>,

    // 线程安全队列与状态
    frame_queue: Arc<(Mutex<VecDeque<(u64, RgbFrame)>>, Condvar)>,
    target_res: Arc<Mutex<(u32, u32)>>,
    is_eof: Arc<AtomicBool>,
    running: Arc<AtomicBool>,

    // 环形缓冲统计（用于向 OSD 反馈已缓存时长与字节大小）
    latest_demux_pts: Arc<AtomicU64>,
    earliest_cache_pts: Arc<AtomicU64>,
    buffered_bytes: Arc<AtomicUsize>,

    // 线程控制信道
    demux_cmd_tx: Sender<DemuxCmd>,
    video_cmd_tx: Sender<VideoCmd>,
    audio_cmd_tx: Sender<AudioCmd>,

    // 线程句柄
    demux_handle: Option<JoinHandle<()>>,
    video_handle: Option<JoinHandle<()>>,
    audio_handle: Option<JoinHandle<()>>,
}

impl PlaybackPipeline {
    /// 初始化并启动多线程播放管线（解封装线程 + 视频解码线程 + 独立音频管线）
    pub fn new<P: AsRef<Path>>(path: P, config: &Config) -> Result<Self> {
        let demuxer = Demuxer::open(&path)?;
        let duration_secs = demuxer.duration();

        // 1. 初始化音频硬件与解码器（如未禁用音频且存在音频流）
        let (audio_player, audio_decoder) = if !config.no_audio {
            if let Some(audio_stream) = demuxer.audio_stream() {
                match AudioPlayer::new() {
                    Ok(player) => {
                        player.set_volume(config.effective_volume(1.0));
                        player.set_mute(config.mute);

                        match AudioDecoder::new(
                            &audio_stream,
                            player.sample_rate(),
                            player.channels(),
                        ) {
                            Ok(decoder) => {
                                log::info!(
                                    "多线程音频管线就绪: 设备=[{}] 采样率={}Hz 声道={}",
                                    player.device_name(),
                                    player.sample_rate(),
                                    player.channels()
                                );
                                (Some(Arc::new(player)), Some(decoder))
                            }
                            Err(e) => {
                                log::warn!("初始化音频解码器失败 ({e})，静音运行");
                                (None, None)
                            }
                        }
                    }
                    Err(e) => {
                        log::warn!("初始化音频输出设备失败 ({e})，静音运行");
                        (None, None)
                    }
                }
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };

        // 2. 初始化视频解码器（按 --hwdec 尝试硬解，失败自动回退软解）
        let video_stream = demuxer.video_stream()?;
        let video_params = SendVideoParams(video_stream.parameters());
        let video_decoder = VideoDecoder::new(&video_stream, config.effective_hwdec())?;
        let source_w = video_decoder.source_width();
        let source_h = video_decoder.source_height();
        let decode_label = Arc::new(Mutex::new(video_decoder.decode_label()));

        // 3. 构建线程间通信通道与共享环形缓冲
        let path_str = path.as_ref().to_string_lossy();
        let is_network = path_str.starts_with("http://")
            || path_str.starts_with("https://")
            || path_str.starts_with("rtsp://")
            || path_str.starts_with("rtmp://");

        let max_forward_bytes = config.effective_forward_cache_bytes(is_network);
        let max_video_back_bytes = config.effective_back_cache_bytes(is_network);
        let max_audio_back_bytes =
            (max_video_back_bytes / 4).clamp(4 * 1024 * 1024, 32 * 1024 * 1024);

        // 音视频压缩包通道容量随缓存配置自适应缩放
        let packet_cap = if is_network {
            ((max_forward_bytes / (1024 * 1024)) * 60).clamp(1500, 15000)
        } else {
            1500
        };
        let (video_packet_tx, video_packet_rx): (
            SyncSender<(u64, Option<Packet>)>,
            Receiver<(u64, Option<Packet>)>,
        ) = mpsc::sync_channel(packet_cap);
        let (audio_packet_tx, audio_packet_rx): (
            SyncSender<(u64, f64, Packet)>,
            Receiver<(u64, f64, Packet)>,
        ) = mpsc::sync_channel(packet_cap);

        let (demux_cmd_tx, demux_cmd_rx) = mpsc::channel();
        let (video_cmd_tx, video_cmd_rx) = mpsc::channel();
        let (audio_cmd_tx, audio_cmd_rx) = mpsc::channel();

        let frame_cap = if is_network { 24 } else { 16 };
        let frame_queue = Arc::new((
            Mutex::new(VecDeque::<(u64, RgbFrame)>::with_capacity(frame_cap)),
            Condvar::new(),
        ));
        let target_res = Arc::new(Mutex::new((source_w, source_h)));
        let is_eof = Arc::new(AtomicBool::new(false));
        let running = Arc::new(AtomicBool::new(true));

        let latest_demux_pts = Arc::new(AtomicU64::new(0));
        let earliest_cache_pts = Arc::new(AtomicU64::new(f64::INFINITY.to_bits()));
        let buffered_bytes = Arc::new(AtomicUsize::new(0));

        // 4. 派生【线程 1: 后台纯解复用 Worker】
        let demux_handle = {
            let running = Arc::clone(&running);
            let is_eof = Arc::clone(&is_eof);
            let latest_demux_pts = Arc::clone(&latest_demux_pts);
            let earliest_cache_pts = Arc::clone(&earliest_cache_pts);
            let buffered_bytes = Arc::clone(&buffered_bytes);
            let loop_playback = config.loop_playback;
            let has_audio = audio_decoder.is_some();

            thread::Builder::new()
                .name("vtplay-demux".into())
                .spawn(move || {
                    Self::demux_worker_loop(
                        demuxer,
                        has_audio,
                        video_packet_tx,
                        audio_packet_tx,
                        demux_cmd_rx,
                        running,
                        is_eof,
                        latest_demux_pts,
                        earliest_cache_pts,
                        buffered_bytes,
                        max_forward_bytes,
                        loop_playback,
                    );
                })
                .map_err(|e| VtplayError::DemuxFailed(format!("派生解封装线程失败: {e}")))?
        };

        // 5. 派生【线程 2: 独立视频解码 Worker】
        let video_handle = {
            let running = Arc::clone(&running);
            let buffered_bytes = Arc::clone(&buffered_bytes);
            let earliest_cache_pts = Arc::clone(&earliest_cache_pts);
            let frame_queue = Arc::clone(&frame_queue);
            let target_res = Arc::clone(&target_res);
            let audio_cmd_tx = audio_cmd_tx.clone();
            let decode_label_clone = Arc::clone(&decode_label);
            let is_eof = Arc::clone(&is_eof);

            thread::Builder::new()
                .name("vtplay-vdecode".into())
                .spawn(move || {
                    video_pipeline::run_video_worker(
                        video_decoder,
                        video_params,
                        decode_label_clone,
                        video_packet_rx,
                        video_cmd_rx,
                        audio_cmd_tx,
                        frame_queue,
                        target_res,
                        buffered_bytes,
                        earliest_cache_pts,
                        max_video_back_bytes,
                        running,
                        is_eof,
                    );
                })
                .map_err(|e| VtplayError::VideoDecodeError(format!("派生视频解码线程失败: {e}")))?
        };

        // 6. 派生【线程 3: 独立音频按需解码 Worker】
        let audio_handle = if let (Some(adec), Some(aplayer)) =
            (audio_decoder, audio_player.clone())
        {
            let running = Arc::clone(&running);
            let buffered_bytes = Arc::clone(&buffered_bytes);
            Some(
                thread::Builder::new()
                    .name("vtplay-adecode".into())
                    .spawn(move || {
                        audio_pipeline::run_audio_worker(
                            adec,
                            aplayer,
                            audio_packet_rx,
                            audio_cmd_rx,
                            buffered_bytes,
                            max_audio_back_bytes,
                            running,
                        );
                    })
                    .map_err(|e| VtplayError::AudioError(format!("派生音频解码线程失败: {e}")))?,
            )
        } else {
            None
        };

        Ok(Self {
            duration_secs,
            source_w,
            source_h,
            decode_label,
            audio_player,
            frame_queue,
            target_res,
            is_eof,
            running,
            latest_demux_pts,
            earliest_cache_pts,
            buffered_bytes,
            demux_cmd_tx,
            video_cmd_tx,
            audio_cmd_tx,
            demux_handle: Some(demux_handle),
            video_handle: Some(video_handle),
            audio_handle,
        })
    }

    /// 纯解复用工作循环（音频与视频均以紧凑压缩包入队）
    #[allow(clippy::too_many_arguments)]
    fn demux_worker_loop(
        mut demuxer: Demuxer,
        has_audio: bool,
        video_packet_tx: SyncSender<(u64, Option<Packet>)>,
        audio_packet_tx: SyncSender<(u64, f64, Packet)>,
        cmd_rx: Receiver<DemuxCmd>,
        running: Arc<AtomicBool>,
        is_eof: Arc<AtomicBool>,
        latest_demux_pts: Arc<AtomicU64>,
        earliest_cache_pts: Arc<AtomicU64>,
        buffered_bytes: Arc<AtomicUsize>,
        max_buffer_bytes: usize,
        loop_playback: bool,
    ) {
        let audio_time_base = demuxer.audio_time_base();
        let video_time_base = demuxer.video_time_base();
        let mut current_gen = 0u64;
        let mut demux_sent_eof = false;

        while running.load(Ordering::Relaxed) {
            while let Ok(cmd) = cmd_rx.try_recv() {
                match cmd {
                    DemuxCmd::Seek(pts, generation) => {
                        if let Err(err) = demuxer.seek(pts) {
                            log::warn!("DemuxCmd::Seek({pts:.2}s, gen={generation}) 失败: {err}");
                        }
                        is_eof.store(false, Ordering::SeqCst);
                        demux_sent_eof = false;
                        current_gen = generation;
                        buffered_bytes.store(0, Ordering::Relaxed);
                        latest_demux_pts.store(pts.to_bits(), Ordering::Relaxed);
                        earliest_cache_pts.store(f64::INFINITY.to_bits(), Ordering::Relaxed);
                    }
                    DemuxCmd::Stop => {
                        running.store(false, Ordering::Relaxed);
                        return;
                    }
                }
            }

            if buffered_bytes.load(Ordering::Relaxed) >= max_buffer_bytes {
                thread::sleep(Duration::from_millis(15));
                continue;
            }

            match demuxer.read_packet() {
                Some((StreamKind::Audio, packet)) => {
                    if has_audio {
                        let size = packet.size();
                        let pts = packet
                            .pts()
                            .map(|p| (p as f64) * audio_time_base)
                            .unwrap_or(0.0);
                        buffered_bytes.fetch_add(size, Ordering::Relaxed);
                        if audio_packet_tx.send((current_gen, pts, packet)).is_err() {
                            break;
                        }
                    }
                }
                Some((StreamKind::Video, packet)) => {
                    let size = packet.size();
                    if let Some(p) = packet.pts() {
                        let pts_secs = (p as f64) * video_time_base;
                        latest_demux_pts.store(pts_secs.to_bits(), Ordering::Relaxed);
                    }
                    buffered_bytes.fetch_add(size, Ordering::Relaxed);
                    if video_packet_tx.send((current_gen, Some(packet))).is_err() {
                        break;
                    }
                }
                Some((StreamKind::Other, _)) => {}
                None => {
                    if loop_playback {
                        let _ = demuxer.seek(0.0);
                        demux_sent_eof = false;
                        continue;
                    }

                    // 仅向视频解码线程发送一次 EOF 信号，由视频解码线程排空尾帧后再置位 is_eof
                    if !demux_sent_eof {
                        if video_packet_tx.send((current_gen, None)).is_err() {
                            break;
                        }
                        demux_sent_eof = true;
                    }
                    thread::sleep(Duration::from_millis(15));
                }
            }
        }
    }

    #[allow(dead_code)]
    pub fn pop_video_frame(&self) -> Option<(u64, RgbFrame)> {
        let (lock, cvar) = &*self.frame_queue;
        let mut q = lock.lock().unwrap();
        let frame = q.pop_front();
        if frame.is_some() {
            cvar.notify_all();
        }
        frame
    }

    pub fn pop_video_frame_timeout(&self, timeout: Duration) -> Option<(u64, RgbFrame)> {
        let (lock, cvar) = &*self.frame_queue;
        let mut q = lock.lock().unwrap();
        if q.is_empty() {
            let (guard, _) = cvar.wait_timeout(q, timeout).ok()?;
            q = guard;
        }
        let frame = q.pop_front();
        if frame.is_some() {
            cvar.notify_all();
        }
        frame
    }

    pub fn current_audio_pts(&self) -> Option<f64> {
        self.audio_player.as_ref().and_then(|p| {
            if p.is_active() {
                Some(p.current_pts())
            } else {
                None
            }
        })
    }

    pub fn set_target_resolution(&self, w: u32, h: u32) {
        {
            let mut res = self.target_res.lock().unwrap();
            if *res == (w, h) {
                return;
            }
            *res = (w, h);
        }

        let _ = self.video_cmd_tx.send(VideoCmd::SetResolution(w, h));
        let (lock, cvar) = &*self.frame_queue;
        let mut q = lock.lock().unwrap();
        q.clear();
        cvar.notify_all();
    }

    /// 执行 Seek 快进/快退（命中双向内存缓存则零断流瞬跳，否则走底层重寻址）
    pub fn seek(&self, target_secs: f64, generation: u64, _current_pts: f64) -> bool {
        let target = target_secs.clamp(0.0, self.duration_secs);
        self.is_eof.store(false, Ordering::SeqCst);

        let latest_pts = f64::from_bits(self.latest_demux_pts.load(Ordering::Relaxed));
        let earliest_pts = f64::from_bits(self.earliest_cache_pts.load(Ordering::Relaxed));
        let can_cache_skip = target >= earliest_pts && (target + 1.5) <= latest_pts;

        {
            let (lock, cvar) = &*self.frame_queue;
            let mut q = lock.lock().unwrap();
            q.clear();
            cvar.notify_all();
        }

        if can_cache_skip {
            let _ = self
                .video_cmd_tx
                .send(VideoCmd::FastForward(target, generation, _current_pts));
            true
        } else {
            self.earliest_cache_pts
                .store(f64::INFINITY.to_bits(), Ordering::Relaxed);
            let _ = self
                .audio_cmd_tx
                .send(AudioCmd::HardSeek(target, generation));
            let _ = self.demux_cmd_tx.send(DemuxCmd::Seek(target, generation));
            let _ = self.video_cmd_tx.send(VideoCmd::Seek(target, generation));
            false
        }
    }

    #[allow(dead_code)]
    pub fn cache_range(&self) -> (f64, f64) {
        let earliest = f64::from_bits(self.earliest_cache_pts.load(Ordering::Relaxed));
        let latest = f64::from_bits(self.latest_demux_pts.load(Ordering::Relaxed));
        let safe_earliest = if earliest.is_finite() {
            earliest
        } else {
            latest
        };
        (safe_earliest, latest)
    }

    pub fn buffer_stats(&self, current_pts: f64) -> (f64, usize) {
        let latest_pts = f64::from_bits(self.latest_demux_pts.load(Ordering::Relaxed));
        let buffered_secs = (latest_pts - current_pts).max(0.0);
        let bytes = self.buffered_bytes.load(Ordering::Relaxed);
        (buffered_secs, bytes)
    }

    pub fn set_paused(&self, paused: bool) {
        if let Some(player) = &self.audio_player {
            player.set_paused(paused);
        }
    }

    pub fn set_volume(&self, vol: f32) {
        if let Some(player) = &self.audio_player {
            player.set_volume(vol);
        }
    }

    pub fn set_speed(&self, speed: f64) {
        if let Some(player) = &self.audio_player {
            player.set_speed(speed);
        }
    }

    #[allow(dead_code)]
    pub fn speed(&self) -> f64 {
        self.audio_player.as_ref().map(|p| p.speed()).unwrap_or(1.0)
    }

    pub fn volume(&self) -> f32 {
        self.audio_player
            .as_ref()
            .map(|p| p.volume())
            .unwrap_or(1.0)
    }

    pub fn toggle_mute(&self) {
        if let Some(player) = &self.audio_player {
            let next = !player.is_muted();
            player.set_mute(next);
        }
    }

    pub fn is_muted(&self) -> bool {
        self.audio_player
            .as_ref()
            .map(|p| p.is_muted())
            .unwrap_or(false)
    }

    pub fn duration(&self) -> f64 {
        self.duration_secs
    }

    pub fn source_width(&self) -> u32 {
        self.source_w
    }

    pub fn source_height(&self) -> u32 {
        self.source_h
    }

    pub fn decode_label(&self) -> String {
        self.decode_label
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| "S/W".to_string())
    }

    /// 播放过程中动态切换硬件/软件解码模式
    pub fn switch_hwdec(&self, mode: HwdecMode, current_pts: f64, generation: u64) {
        let _ = self
            .video_cmd_tx
            .send(VideoCmd::SwitchHwdec(mode, current_pts, generation));
    }

    pub fn is_eof(&self) -> bool {
        let (lock, _) = &*self.frame_queue;
        let q = lock.lock().unwrap();
        self.is_eof.load(Ordering::Acquire) && q.is_empty()
    }

    /// 返回当前音频输出缓冲区内尚未播完的剩余时长（秒）
    pub fn audio_buffered_secs(&self) -> f64 {
        self.audio_player
            .as_ref()
            .filter(|p| p.is_active())
            .map_or(0.0, |p| p.buffered_duration())
    }
}

impl Drop for PlaybackPipeline {
    fn drop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        let _ = self.demux_cmd_tx.send(DemuxCmd::Stop);
        let _ = self.video_cmd_tx.send(VideoCmd::Stop);
        let _ = self.audio_cmd_tx.send(AudioCmd::Stop);
        let (_, cvar) = &*self.frame_queue;
        cvar.notify_all();

        if let Some(h) = self.demux_handle.take() {
            let _ = h.join();
        }
        if let Some(h) = self.video_handle.take() {
            let _ = h.join();
        }
        if let Some(h) = self.audio_handle.take() {
            let _ = h.join();
        }
    }
}
