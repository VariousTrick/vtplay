// 独立视频解码与关键帧内存缓存跳转管线（可配置后向包缓存 + hr-seek=no 关键帧跳转）
use crate::config::HwdecMode;
use crate::core::audio_pipeline::AudioCmd;
use crate::core::decoder::VideoDecoder;
use crate::render::buffer::RgbFrame;
use ffmpeg_next::Packet;
use ffmpeg_next::codec::Parameters;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

/// 跨线程传递的编码参数封装（初始化时从 Stream 克隆，仅由视频解码线程读取）
pub(crate) struct SendVideoParams(pub Parameters);
unsafe impl Send for SendVideoParams {}

/// 视频工作线程控制指令
#[derive(Debug, Clone, Copy)]
pub(crate) enum VideoCmd {
    Seek(f64, u64),
    FastForward(f64, u64, f64),
    SwitchHwdec(HwdecMode, f64, u64),
    SetResolution(u32, u32),
    Stop,
}

/// 暂存队列中的待解码视频包（显式追踪是否仍计入前向 buffered_bytes，避免重复扣减）
struct StagedPacket {
    epoch: u64,
    packet: Option<Packet>,
    counted_in_buffered: bool,
}

/// 视频解码与色彩转换工作循环（高优先级并行解码器）
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_video_worker(
    mut decoder: VideoDecoder,
    video_params: SendVideoParams,
    decode_label: Arc<Mutex<String>>,
    packet_rx: Receiver<(u64, Option<Packet>)>,
    cmd_rx: Receiver<VideoCmd>,
    audio_cmd_tx: Sender<AudioCmd>,
    frame_queue: Arc<(Mutex<VecDeque<(u64, RgbFrame)>>, Condvar)>,
    target_res: Arc<Mutex<(u32, u32)>>,
    buffered_bytes: Arc<AtomicUsize>,
    earliest_cache_pts: Arc<AtomicU64>,
    max_history_bytes: usize,
    running: Arc<AtomicBool>,
    is_eof: Arc<AtomicBool>,
) {
    let mut current_render_gen = 0u64;
    let mut current_demux_epoch = 0u64;
    let mut fast_forward_target: Option<f64> = None;
    let mut need_audio_snap = true;
    let mut decode_err_count: u64 = 0;
    let time_base = decoder.time_base();

    let mut history_packets: VecDeque<(f64, bool, Packet)> = VecDeque::new();
    let mut history_bytes: usize = 0;
    let mut staging_packets: VecDeque<StagedPacket> = VecDeque::new();
    earliest_cache_pts.store(f64::INFINITY.to_bits(), Ordering::Relaxed);

    while running.load(Ordering::Relaxed) {
        while let Ok(cmd) = cmd_rx.try_recv() {
            match cmd {
                VideoCmd::Seek(pts, generation) => {
                    let _ = pts;
                    current_render_gen = generation;
                    current_demux_epoch = generation;
                    fast_forward_target = None;
                    need_audio_snap = true;
                    decoder.flush();
                    history_packets.clear();
                    history_bytes = 0;
                    staging_packets.clear();
                    // 尚未收到新段落首个关键帧前，标记为 INFINITY，避免误判命中回看缓存
                    earliest_cache_pts.store(f64::INFINITY.to_bits(), Ordering::Relaxed);
                    while let Ok((ep, pkt_opt)) = packet_rx.try_recv() {
                        if ep >= current_demux_epoch {
                            staging_packets.push_back(StagedPacket {
                                epoch: ep,
                                packet: pkt_opt,
                                counted_in_buffered: true,
                            });
                        } else if let Some(pkt) = pkt_opt {
                            sub_buffered_bytes(&buffered_bytes, pkt.size());
                        }
                    }
                    let (lock, cvar) = &*frame_queue;
                    let mut q = lock.lock().unwrap();
                    q.clear();
                    cvar.notify_all();
                }
                VideoCmd::FastForward(target, generation, current_pts) => {
                    current_render_gen = generation;
                    decoder.flush();
                    {
                        let (lock, cvar) = &*frame_queue;
                        let mut q = lock.lock().unwrap();
                        q.clear();
                        cvar.notify_all();
                    }

                    while let Ok((ep, pkt_opt)) = packet_rx.try_recv() {
                        staging_packets.push_back(StagedPacket {
                            epoch: ep,
                            packet: pkt_opt,
                            counted_in_buffered: true,
                        });
                    }

                    let mut all_packets: VecDeque<(f64, bool, Packet, bool)> = VecDeque::new();
                    for (pts, is_key, pkt) in history_packets.drain(..) {
                        all_packets.push_back((pts, is_key, pkt, false));
                    }
                    history_bytes = 0;

                    for sp in staging_packets.drain(..) {
                        if sp.epoch >= current_demux_epoch {
                            if let Some(pkt) = sp.packet {
                                let pts_secs = pkt
                                    .pts()
                                    .or_else(|| pkt.dts())
                                    .map(|p| (p as f64) * time_base)
                                    .unwrap_or(0.0);
                                let is_key = pkt.is_key();
                                all_packets.push_back((
                                    pts_secs,
                                    is_key,
                                    pkt,
                                    sp.counted_in_buffered,
                                ));
                            }
                        } else if sp.counted_in_buffered {
                            if let Some(pkt) = sp.packet {
                                sub_buffered_bytes(&buffered_bytes, pkt.size());
                            }
                        }
                    }

                    let mut best_before: Option<(usize, f64)> = None;
                    let mut best_after: Option<(usize, f64)> = None;
                    for (idx, (pts, is_key, _pkt, _)) in all_packets.iter().enumerate() {
                        if !*is_key {
                            continue;
                        }
                        if *pts <= target {
                            best_before = Some((idx, *pts));
                        } else {
                            best_after = Some((idx, *pts));
                            break;
                        }
                    }

                    let key_idx = if target > current_pts {
                        match (best_before, best_after) {
                            (Some((bi, bp)), Some((ai, ap))) => {
                                if bp > current_pts + 0.3 && (target - bp) <= (ap - target) {
                                    bi
                                } else {
                                    ai
                                }
                            }
                            (Some((bi, _)), None) => bi,
                            (None, Some((ai, _))) => ai,
                            (None, None) => 0,
                        }
                    } else {
                        match (best_before, best_after) {
                            (Some((bi, _bp)), Some((ai, ap))) => {
                                // 向后跳转时，只有当 best_after 明显早于当前位置（>=1s）且更靠近 target 时才选它；
                                // 否则优先跳到 best_before，避免卡在当前 GOP 关键帧原地踏步
                                if ap < current_pts - 1.0 && (ap - target) < (target - _bp) {
                                    ai
                                } else {
                                    bi
                                }
                            }
                            (Some((bi, _)), None) => bi,
                            (None, Some((ai, _))) => ai,
                            (None, None) => 0,
                        }
                    };

                    for _ in 0..key_idx {
                        if let Some((p, is_key, pkt, counted)) = all_packets.pop_front() {
                            let sz = pkt.size();
                            if counted {
                                sub_buffered_bytes(&buffered_bytes, sz);
                            }
                            history_bytes += sz;
                            history_packets.push_back((p, is_key, pkt));
                        }
                    }

                    let (target_w, target_h) = *target_res.lock().unwrap();
                    let mut reached = false;

                    while let Some((pts, is_key, pkt, counted)) = all_packets.pop_front() {
                        let sz = pkt.size();
                        if counted {
                            sub_buffered_bytes(&buffered_bytes, sz);
                        }

                        if target_w > 0 && target_h > 0 {
                            if let Ok(frames) = decoder.decode_packet(&pkt, target_w, target_h) {
                                if !frames.is_empty() {
                                    let snap_pts = frames[0].pts;
                                    let _ = audio_cmd_tx
                                        .send(AudioCmd::SnapTo(snap_pts, current_render_gen));
                                    for frame in frames {
                                        reached = true;
                                        let (lock, cvar) = &*frame_queue;
                                        let mut q = lock.lock().unwrap();
                                        q.push_back((current_render_gen, frame));
                                        cvar.notify_all();
                                    }
                                    history_bytes += sz;
                                    history_packets.push_back((pts, is_key, pkt));
                                    break;
                                }
                            }
                        }
                        history_bytes += sz;
                        history_packets.push_back((pts, is_key, pkt));
                    }

                    for (_pts, _is_key, pkt, counted) in all_packets {
                        staging_packets.push_back(StagedPacket {
                            epoch: current_demux_epoch,
                            packet: Some(pkt),
                            counted_in_buffered: counted,
                        });
                    }

                    while history_bytes > max_history_bytes && history_packets.len() > 10 {
                        if let Some((_, _, old_pkt)) = history_packets.pop_front() {
                            history_bytes = history_bytes.saturating_sub(old_pkt.size());
                        }
                    }
                    update_earliest_key_pts(&history_packets, &earliest_cache_pts);

                    if !reached {
                        fast_forward_target = Some(target);
                        need_audio_snap = true;
                    } else {
                        fast_forward_target = None;
                        need_audio_snap = false;
                    }
                }
                VideoCmd::SwitchHwdec(new_mode, current_pts, generation) => {
                    if let Ok(new_dec) =
                        VideoDecoder::from_parameters(&video_params.0, time_base, new_mode)
                    {
                        if let Ok(mut lbl) = decode_label.lock() {
                            *lbl = new_dec.decode_label();
                        }
                        decoder = new_dec;
                    }
                    // 重建解码器后优先从历史缓存中最近的关键帧重放解码，避免长 GOP 卡到下一个 I 帧
                    current_render_gen = generation;
                    {
                        let (lock, cvar) = &*frame_queue;
                        let mut q = lock.lock().unwrap();
                        q.clear();
                        cvar.notify_all();
                    }
                    replay_history_to_staging(
                        &mut history_packets,
                        &mut history_bytes,
                        &mut staging_packets,
                        current_demux_epoch,
                        current_pts,
                        &earliest_cache_pts,
                    );
                    fast_forward_target = Some(current_pts);
                    need_audio_snap = true;
                }
                VideoCmd::SetResolution(w, h) => {
                    let (lock, cvar) = &*frame_queue;
                    let mut q = lock.lock().unwrap();
                    q.clear();
                    cvar.notify_all();
                    let _ = (w, h);
                }
                VideoCmd::Stop => {
                    running.store(false, Ordering::Relaxed);
                    return;
                }
            }
        }

        let (target_w, target_h) = *target_res.lock().unwrap();
        if target_w == 0 || target_h == 0 {
            thread::sleep(Duration::from_millis(5));
            continue;
        }

        let StagedPacket {
            epoch: pkt_gen,
            packet: packet_opt,
            counted_in_buffered,
        } = if let Some(item) = staging_packets.pop_front() {
            item
        } else {
            match packet_rx.recv_timeout(Duration::from_millis(15)) {
                Ok((epoch, packet)) => StagedPacket {
                    epoch,
                    packet,
                    counted_in_buffered: true,
                },
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        };

        if let Some(packet) = &packet_opt {
            let size = packet.size();
            if counted_in_buffered {
                sub_buffered_bytes(&buffered_bytes, size);
            }
            let pts_secs = packet
                .pts()
                .or_else(|| packet.dts())
                .map(|p| (p as f64) * time_base)
                .unwrap_or(0.0);
            let is_key = packet.is_key();
            history_bytes += size;
            history_packets.push_back((pts_secs, is_key, packet.clone()));

            while history_bytes > max_history_bytes && history_packets.len() > 10 {
                if let Some((_, _, old_pkt)) = history_packets.pop_front() {
                    history_bytes = history_bytes.saturating_sub(old_pkt.size());
                }
            }
            update_earliest_key_pts(&history_packets, &earliest_cache_pts);
        }

        if pkt_gen < current_demux_epoch {
            continue;
        }

        let (frames, hit_eof) = match packet_opt {
            Some(packet) => {
                let res = if let Some(target) = fast_forward_target {
                    decoder.decode_packet_from_pts(&packet, target, target_w, target_h)
                } else {
                    decoder.decode_packet(&packet, target_w, target_h)
                };
                let decoded = match res {
                    Ok(f) => f,
                    Err(e) => {
                        decode_err_count += 1;
                        if decode_err_count <= 5 || decode_err_count % 50 == 0 {
                            log::warn!("视频解码异常 (累计 {} 次): {}", decode_err_count, e);
                        }
                        Vec::new()
                    }
                };
                (decoded, false)
            }
            None => {
                let mut drained = match decoder.drain_eof(target_w, target_h) {
                    Ok(f) => f,
                    Err(e) => {
                        decode_err_count += 1;
                        log::warn!("视频 EOF 排空异常: {}", e);
                        Vec::new()
                    }
                };
                if let Some(target) = fast_forward_target {
                    drained.retain(|f| f.pts >= target);
                }
                (drained, true)
            }
        };

        for frame in frames {
            if fast_forward_target.is_some() {
                fast_forward_target = None;
            }
            if need_audio_snap {
                need_audio_snap = false;
                let _ = audio_cmd_tx.send(AudioCmd::SnapTo(frame.pts, current_render_gen));
            }

            let (lock, cvar) = &*frame_queue;
            let mut q = lock.lock().unwrap();
            while q.len() >= 16 && running.load(Ordering::Relaxed) {
                match cvar.wait_timeout(q, Duration::from_millis(15)) {
                    Ok((guard, _)) => q = guard,
                    Err(poisoned) => {
                        q = poisoned.into_inner().0;
                        break;
                    }
                }
                if !running.load(Ordering::Relaxed) {
                    return;
                }
            }
            q.push_back((current_render_gen, frame));
            cvar.notify_all();
        }

        if hit_eof {
            is_eof.store(true, Ordering::Release);
        }
    }
}

fn replay_history_to_staging(
    history_packets: &mut VecDeque<(f64, bool, Packet)>,
    history_bytes: &mut usize,
    staging_packets: &mut VecDeque<StagedPacket>,
    current_demux_epoch: u64,
    current_pts: f64,
    earliest_cache_pts: &AtomicU64,
) {
    let Some(key_idx) = history_packets
        .iter()
        .rposition(|(p, is_key, _)| *is_key && *p <= current_pts + 0.05)
    else {
        return;
    };

    let mut replayed = VecDeque::new();
    for (_, _, pkt) in history_packets.drain(key_idx..) {
        *history_bytes = history_bytes.saturating_sub(pkt.size());
        replayed.push_back(StagedPacket {
            epoch: current_demux_epoch,
            packet: Some(pkt),
            counted_in_buffered: false,
        });
    }
    while let Some(item) = staging_packets.pop_front() {
        replayed.push_back(item);
    }
    *staging_packets = replayed;
    update_earliest_key_pts(history_packets, earliest_cache_pts);
}

fn sub_buffered_bytes(buffered_bytes: &AtomicUsize, sz: usize) {
    let _ = buffered_bytes.try_update(Ordering::Relaxed, Ordering::Relaxed, |b| {
        Some(b.saturating_sub(sz))
    });
}

/// 仅记录后向缓存中“最早可解码关键帧”的 PTS；若暂无关键帧则记为 INFINITY
fn update_earliest_key_pts(
    history_packets: &VecDeque<(f64, bool, Packet)>,
    earliest_cache_pts: &AtomicU64,
) {
    let earliest_key = history_packets
        .iter()
        .find(|(_, is_key, _)| *is_key)
        .map(|(pts, _, _)| *pts)
        .unwrap_or(f64::INFINITY);
    earliest_cache_pts.store(earliest_key.to_bits(), Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_replay_history_to_staging_drains_updates_earliest_key_and_marks_uncounted() {
        let mut history = VecDeque::new();
        history.push_back((1.0, true, Packet::new(100)));
        history.push_back((2.0, false, Packet::new(50)));
        history.push_back((5.0, true, Packet::new(200)));
        history.push_back((6.0, false, Packet::new(80)));
        let mut history_bytes = 430usize;

        let mut staging = VecDeque::new();
        staging.push_back(StagedPacket {
            epoch: 3,
            packet: Some(Packet::new(60)),
            counted_in_buffered: true,
        });

        let earliest = AtomicU64::new(f64::INFINITY.to_bits());
        replay_history_to_staging(
            &mut history,
            &mut history_bytes,
            &mut staging,
            3,
            6.2,
            &earliest,
        );

        // 从 5.0s 关键帧起移出 2 个包，history 剩 [1.0s(key), 2.0s]，earliest 更新为 1.0s
        assert_eq!(history.len(), 2);
        assert_eq!(history_bytes, 150);
        assert_eq!(f64::from_bits(earliest.load(Ordering::Relaxed)), 1.0);

        // staging 变为 [5.0s(false), 6.0s(false), 原60B包(true)]
        assert_eq!(staging.len(), 3);
        assert!(!staging[0].counted_in_buffered);
        assert!(!staging[1].counted_in_buffered);
        assert!(staging[2].counted_in_buffered);
    }

    #[test]
    fn test_staged_packet_replay_does_not_double_subtract_buffered_bytes() {
        let buffered = AtomicUsize::new(1000);
        let from_rx = StagedPacket {
            epoch: 1,
            packet: None,
            counted_in_buffered: true,
        };
        let from_replay = StagedPacket {
            epoch: 1,
            packet: None,
            counted_in_buffered: false,
        };
        if from_rx.counted_in_buffered {
            sub_buffered_bytes(&buffered, 400);
        }
        if from_replay.counted_in_buffered {
            sub_buffered_bytes(&buffered, 400);
        }
        assert_eq!(buffered.load(Ordering::Relaxed), 600);
    }
}
