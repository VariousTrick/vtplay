// 应用程序核心控制器模块（驱动多线程音视频管线、TUI 渲染主循环）
use crate::config::{Config, RenderMode};
use crate::core::clock::{MasterClock, SyncDecision};
use crate::core::pipeline::PlaybackPipeline;
use crate::error::{Result, VtplayError};
use crate::i18n::{I18n, Lang};
use crate::render::{Layout, RenderEngine, buffer::RgbFrame};
use crate::subtitle::{SubtitleRenderKey, SubtitleState};
use crate::tui::{
    AppSettings, FavoritesManager, HistoryManager, LoopMode, OsdState, PlayerAction, PlaylistEntry,
    PlaylistState, PlaylistTab, TerminalGuard, drain_actions, drain_raw_inputs, drain_raw_keys,
    parse_single_path_input, parse_time_input, pixel_osd::PixelFontRenderer, text_width::str_width,
};
use crossterm::terminal;
use std::io::{BufWriter, Write, stdout};
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

const KITTY_SUBTITLE_ID: u32 = 9003;

/// vtplay 应用主控制器
pub struct App {
    config: Config,
    clock: MasterClock,
    render_engine: RenderEngine,
    osd_state: OsdState,
    pixel_font: PixelFontRenderer,
    subtitle_state: SubtitleState,
    subtitle_font: PixelFontRenderer,
    pending_sub_drop: Option<PathBuf>,
    lang: Lang,
    playlist: PlaylistState,
    settings: AppSettings,
    pending_switch: Option<PlaylistEntry>,
    running: bool,
    last_seek_at: Option<Instant>,
    current_seek_gen: u64,
    pending_seek_snap: bool,
    needs_paused_redraw: bool,
    speed: f64,
    ab_loop_a: Option<f64>,
    ab_loop_b: Option<f64>,
    last_ab_jump_at: Option<Instant>,
    default_transform: crate::render::transform::VideoTransform,
    auto_mode: bool,
}

impl App {
    #[allow(dead_code)]
    pub fn new(config: Config) -> Self {
        let queue = config
            .file
            .as_ref()
            .map(|f| {
                vec![PlaylistEntry::from_path_or_url(
                    f.to_string_lossy().to_string(),
                    config.start,
                )]
            })
            .unwrap_or_default();
        Self::with_playlist(config, queue, 0)
    }

    pub fn with_playlist(config: Config, queue: Vec<PlaylistEntry>, start_idx: usize) -> Self {
        let settings = AppSettings::load();
        let mut effective_config = config;
        let auto_mode = effective_config
            .render_mode
            .unwrap_or(settings.default_render_mode)
            == RenderMode::Auto;
        let eff_mode = effective_config.effective_render_mode(settings.default_render_mode);
        let eff_vol = effective_config.effective_volume(settings.default_volume);
        effective_config.render_mode = Some(eff_mode);
        effective_config.volume = Some(eff_vol);
        effective_config.default_net_cache_mb = Some(settings.cache_mb);
        effective_config.default_back_cache_mb = Some(settings.back_cache_mb);
        let lang = settings.language.resolve();
        let mut osd = OsdState::new(eff_mode, eff_vol, effective_config.mute);
        osd.lang = lang;
        osd.osd_font_size = settings.osd_font_size;
        osd.osd_position = settings.osd_position;
        osd.osd_bar = settings.osd_bar;
        osd.osd_seek_percent = settings.osd_seek_percent;
        osd.colors = settings.colors.clone();
        let pixel_font = PixelFontRenderer::with_font(&settings.osd_font);
        let subtitle_font = PixelFontRenderer::with_font(&settings.sub_font);
        let subtitle_state = SubtitleState::new(settings.sub_enabled);
        let playing_idx = if queue.is_empty() {
            None
        } else {
            Some(start_idx.min(queue.len() - 1))
        };

        let mut render_engine = RenderEngine::new(
            eff_mode,
            effective_config.color_filter,
            settings.custom_hue_deg,
            settings.custom_hue_width,
        );
        render_engine.set_filter_lang(lang);
        let default_transform = effective_config.effective_transform(
            settings.default_rotation,
            settings.default_flip_h,
            settings.default_flip_v,
        );
        render_engine.set_transform(default_transform);
        osd.transform_label = if default_transform.is_identity() {
            None
        } else {
            Some(default_transform.label(lang))
        };
        if let Some(ref lut_path) = effective_config.lut_file {
            if let Err(err) = render_engine.load_filter_lut(lut_path) {
                log::warn!("加载外部 .cube LUT 失败: {}", err);
                osd.trigger_notice(I18n(lang).notice_lut_default_failed());
            }
        } else if !settings.default_lut.trim().is_empty() {
            let trimmed = settings.default_lut.trim();
            let candidate = std::path::Path::new(trimmed);
            let resolved = if candidate.is_file() {
                Some(candidate.to_path_buf())
            } else {
                crate::tui::settings::config_dir().and_then(|d| {
                    let dir = d.join("luts");
                    let direct = dir.join(trimmed);
                    if direct.is_file() {
                        return Some(direct);
                    }
                    let with_ext = dir.join(format!("{trimmed}.cube"));
                    if with_ext.is_file() {
                        return Some(with_ext);
                    }
                    None
                })
            };
            if let Some(path) = resolved {
                if let Err(err) = render_engine.load_filter_lut(&path) {
                    log::warn!("加载默认 .cube LUT 失败: {}", err);
                }
            }
        }
        osd.filter_label = render_engine.active_filter_label();

        Self {
            render_engine,
            config: effective_config,
            clock: MasterClock::new(),
            osd_state: osd,
            pixel_font,
            subtitle_state,
            subtitle_font,
            pending_sub_drop: None,
            lang,
            playlist: PlaylistState::new(queue, playing_idx),
            settings,
            pending_switch: None,
            running: true,
            last_seek_at: None,
            current_seek_gen: 0,
            pending_seek_snap: false,
            needs_paused_redraw: false,
            speed: 1.0,
            ab_loop_a: None,
            ab_loop_b: None,
            last_ab_jump_at: None,
            default_transform,
            auto_mode,
        }
    }

    /// 启动应用主生命周期（全程保持备用屏幕与 Raw Mode，支持播放列表无缝切流），返回 (最终播放时间戳, 总时长)
    pub fn run(&mut self) -> Result<(f64, f64)> {
        // 初始化 FFmpeg 并彻底静音底层 stderr 日志（杜绝在 TUI 备用屏幕下输出换行导致终端画面顶滚错位）
        ffmpeg_next::init()
            .map_err(|e| VtplayError::FfmpegError(format!("FFmpeg 初始化失败: {e}")))?;
        unsafe {
            ffmpeg_next::ffi::av_log_set_level(ffmpeg_next::ffi::AV_LOG_QUIET);
        }

        let mut current_entry = if let Some(idx) = self.playlist.playing_idx {
            self.playlist.queue.get(idx).cloned()
        } else {
            self.config.file.as_ref().map(|f| {
                PlaylistEntry::from_path_or_url(f.to_string_lossy().to_string(), self.config.start)
            })
        }
        .ok_or_else(|| VtplayError::FileNotFound(PathBuf::from("<未指定媒体目标>")))?;

        // 激活终端接管保护（整个多集播放会话期间仅接管一次，切换视频不闪屏）
        let _guard = TerminalGuard::new()?;
        let mut out_writer = BufWriter::with_capacity(8 * 1024 * 1024, stdout());
        // 按需探测启动协议，指定字符模式时不执行任何图形探测，保证秒开
        if self.auto_mode {
            if RenderEngine::supports_kitty() {
                let _ = self.render_engine.probe_kitty_shm(&mut out_writer);
                self.osd_state.kitty_shm = self.render_engine.is_kitty_shm_enabled();
            } else if self.render_engine.probe_sixel(&mut out_writer) {
                self.render_engine.set_mode(RenderMode::Sixel);
                self.osd_state.mode = RenderMode::Sixel;
            }
        } else if self.render_engine.current_mode() == RenderMode::Kitty {
            if RenderEngine::supports_kitty() {
                let _ = self.render_engine.probe_kitty_shm(&mut out_writer);
                self.osd_state.kitty_shm = self.render_engine.is_kitty_shm_enabled();
            } else if self.render_engine.probe_sixel(&mut out_writer) {
                self.render_engine.set_mode(RenderMode::Sixel);
                self.osd_state.mode = RenderMode::Sixel;
                self.osd_state
                    .trigger_notice(self.i18n().tr("notice.fallback_kitty_to_sixel"));
            } else {
                self.render_engine.set_mode(RenderMode::HalfBlock);
                self.osd_state.mode = RenderMode::HalfBlock;
                self.osd_state
                    .trigger_notice(self.i18n().tr("notice.fallback_kitty_to_half"));
            }
        } else if self.render_engine.current_mode() == RenderMode::Sixel
            && !self.render_engine.probe_sixel(&mut out_writer)
        {
            self.render_engine.set_mode(RenderMode::HalfBlock);
            self.osd_state.mode = RenderMode::HalfBlock;
            self.osd_state
                .trigger_notice(self.i18n().tr("notice.fallback_sixel_to_half"));
        }
        let mut last_result = (0.0, 0.0);

        while self.running {
            self.clock = MasterClock::new();
            self.clock.set_speed(self.speed);
            self.osd_state.paused = false;
            self.osd_state.current_secs = 0.0;
            self.osd_state.total_secs = 0.0;
            self.osd_state.speed = self.speed;
            // 切集时自动清除 A-B 片段循环，避免带入下一部视频
            self.ab_loop_a = None;
            self.ab_loop_b = None;
            self.osd_state.ab_loop = (None, None);
            if self.settings.reset_transform_on_next {
                self.render_engine.set_transform(self.default_transform);
                self.osd_state.transform_label = if self.default_transform.is_identity() {
                    None
                } else {
                    Some(self.default_transform.label(self.lang))
                };
            }
            self.current_seek_gen = 0;
            self.pending_seek_snap = false;

            let (last_pts, duration, reached_eof) =
                match self.play_single_entry(&current_entry, &mut out_writer) {
                    Ok(res) => res,
                    Err(err) => {
                        log::warn!("播放条目失败 ({}): {}", current_entry.url_or_path, err);
                        if let Some((_, next_entry)) = self.playlist.step_track(1) {
                            if next_entry.url_or_path != current_entry.url_or_path {
                                let msg = self
                                    .i18n()
                                    .tr_fmt("notice.skip_unplayable", &[("err", &err.to_string())]);
                                self.osd_state.trigger_notice(msg);
                                current_entry = next_entry;
                                continue;
                            }
                        }
                        return Err(err);
                    }
                };
            last_result = (last_pts, duration);
            HistoryManager::record(&current_entry.url_or_path, last_pts, duration);
            self.playlist.refresh_caches();

            if let Some(next_entry) = self.pending_switch.take() {
                // 清空旧视频残影并无缝切至新选中条目
                write!(
                    out_writer,
                    "\x1b_Ga=d,d=A,q=2\x1b\\\x1b_Ga=d,d=a,q=2\x1b\\\x1b[2J\x1b[1;1H"
                )?;
                out_writer.flush()?;
                current_entry = next_entry;
                continue;
            }

            if reached_eof {
                let next_target = match self.settings.loop_mode {
                    LoopMode::StopAtEnd => None,
                    LoopMode::Sequential => self.playlist.step_track(1).map(|(_, e)| e),
                    LoopMode::LoopPlaylist => {
                        self.playlist.step_track(1).map(|(_, e)| e).or_else(|| {
                            if self.playlist.queue.is_empty() {
                                None
                            } else {
                                self.playlist.playing_idx = Some(0);
                                self.playlist.queue.first().cloned()
                            }
                        })
                    }
                    LoopMode::LoopSingle => {
                        let mut replay = current_entry.clone();
                        replay.start_pts = None;
                        Some(replay)
                    }
                };
                if let Some(next_entry) = next_target {
                    write!(
                        out_writer,
                        "\x1b_Ga=d,d=A,q=2\x1b\\\x1b_Ga=d,d=a,q=2\x1b\\\x1b[2J\x1b[1;1H"
                    )?;
                    out_writer.flush()?;
                    current_entry = next_entry;
                    continue;
                }
            }

            break;
        }

        Ok(last_result)
    }

    fn play_single_entry<W: Write>(
        &mut self,
        entry: &PlaylistEntry,
        out_writer: &mut W,
    ) -> Result<(f64, f64, bool)> {
        let file_path = PathBuf::from(&entry.url_or_path);
        let path_str = &entry.url_or_path;
        let is_network_url = path_str.starts_with("http://")
            || path_str.starts_with("https://")
            || path_str.starts_with("rtsp://")
            || path_str.starts_with("rtmp://");
        if !is_network_url && !file_path.exists() {
            return Err(VtplayError::FileNotFound(file_path));
        }

        self.pending_sub_drop = None;
        self.osd_state.sub_confirm_prompt = None;
        self.osd_state.sub_path_input = None;
        if !is_network_url {
            if let Some(err) = self.subtitle_state.load_for_video(
                &file_path,
                self.config.sub_file.as_deref(),
                self.settings.sub_enabled,
            ) {
                self.osd_state.trigger_notice(err.format_message(self.i18n()));
            }
        } else if let Some(ref sub) = self.config.sub_file {
            if let Some(err) =
                self.subtitle_state
                    .load_for_video(&file_path, Some(sub.as_path()), true)
            {
                self.osd_state.trigger_notice(err.format_message(self.i18n()));
            }
        } else {
            self.subtitle_state.cues.clear();
            self.subtitle_state.tracks.clear();
            self.subtitle_state.active_track = None;
            self.subtitle_state.invalidate_cache();
        }

        // 启动工业级多线程解耦管线（后台启动 Demuxer + AudioWorker + VideoWorker）
        let pipeline = PlaybackPipeline::new(&file_path, &self.config)?;
        pipeline.set_speed(self.speed);
        let duration = pipeline.duration();
        self.osd_state.total_secs = duration;
        self.osd_state.media_name = std::path::Path::new(path_str)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(path_str)
            .to_string();
        self.osd_state.source_width = pipeline.source_width();
        self.osd_state.source_height = pipeline.source_height();
        self.osd_state.decode_label = pipeline.decode_label();

        let start_opt = entry.start_pts;
        if let Some(start_secs) = start_opt {
            if start_secs > 0.0 {
                let max_target = (duration - 0.5).max(0.0);
                let target = start_secs.clamp(0.0, max_target);
                self.current_seek_gen += 1;
                self.pending_seek_snap = true;
                self.clock.seek_to(target);
                pipeline.seek(target, self.current_seek_gen, 0.0);
            }
        }

        log::info!(
            "多线程播放管线已就绪: 时长={:.2}s, 视频分辨率={}x{}",
            pipeline.duration(),
            pipeline.source_width(),
            pipeline.source_height()
        );

        let (term_w, term_h) = terminal::size()?;
        let mut last_term_w = term_w;
        let mut last_sidebar_w = self.playlist.sidebar_width(term_w);
        let avail_w = term_w.saturating_sub(last_sidebar_w).max(20);
        let diag_rows = self.non_kitty_diag_rows();
        let sub_rows = self.non_kitty_sub_rows(term_h);
        let video_term_h = match self.render_engine.current_mode() {
            RenderMode::Kitty => term_h,
            _ => term_h.saturating_sub(1 + diag_rows + sub_rows).max(1),
        };
        let (mut initial_layout, init_w, init_h) = self.calculate_contain_layout(
            pipeline.source_width(),
            pipeline.source_height(),
            avail_w,
            video_term_h,
        );
        initial_layout.pad_y += diag_rows;
        pipeline.set_target_resolution(init_w, init_h);

        let mut last_layout = initial_layout;
        let mut last_target_w = init_w;
        let mut last_target_h = init_h;
        let mut last_transform = self.render_engine.transform();
        let mut last_diag_rows = diag_rows;
        let mut last_sub_rows = sub_rows;
        let mut last_raw_frame: Option<RgbFrame> = None;
        let mut last_paused_osd_draw = Instant::now() - Duration::from_secs(1);
        let eff_max_fps = self.config.effective_max_fps(self.settings.max_fps);
        let min_frame_interval = if eff_max_fps > 0 {
            Some(Duration::from_secs_f64(1.0 / eff_max_fps as f64))
        } else {
            None
        };
        let mut last_render_at: Option<Instant> = None;
        self.needs_paused_redraw = false;
        let mut final_pts = start_opt.unwrap_or(0.0);
        let mut reached_eof = false;

        while self.running && self.pending_switch.is_none() {
            // 1. 处理用户键盘事件
            let mode_changed = self.handle_input_events(&pipeline, path_str, out_writer)?;
            if !self.running || self.pending_switch.is_some() {
                break;
            }

            // 2. 暂停状态响应（停止帧提取与时钟步进，但持续响应键盘、列表与 OSD 状态更新）
            if self.osd_state.paused {
                let (cur_term_w, cur_term_h) = terminal::size()?;
                let sidebar_w = self.playlist.sidebar_width(cur_term_w);
                let avail_w = cur_term_w.saturating_sub(sidebar_w).max(20);
                let diag_rows = self.non_kitty_diag_rows();
                let sub_rows = self.non_kitty_sub_rows(cur_term_h);
                let cur_video_h = match self.render_engine.current_mode() {
                    RenderMode::Kitty => cur_term_h,
                    _ => cur_term_h.saturating_sub(1 + diag_rows + sub_rows).max(1),
                };
                let transform_changed = self.render_engine.transform() != last_transform;
                let mut paused_dirty = mode_changed
                    || transform_changed
                    || diag_rows != last_diag_rows
                    || sub_rows != last_sub_rows
                    || self.needs_paused_redraw
                    || self.osd_state.active_popup.is_some();
                if mode_changed
                    || transform_changed
                    || diag_rows != last_diag_rows
                    || sub_rows != last_sub_rows
                    || cur_term_w != last_term_w
                    || sidebar_w != last_sidebar_w
                    || cur_video_h != last_layout.term_h
                {
                    paused_dirty = true;
                    if transform_changed
                        || diag_rows != last_diag_rows
                        || sub_rows != last_sub_rows
                        || sidebar_w != last_sidebar_w
                        || cur_term_w != last_term_w
                        || cur_video_h != last_layout.term_h
                    {
                        write!(
                            out_writer,
                            "\x1b_Ga=d,d=A,q=2\x1b\\\x1b_Ga=d,d=a,q=2\x1b\\\x1b[2J"
                        )?;
                        self.osd_state.invalidate_kitty_layers();
                        self.subtitle_state.invalidate_cache();
                        self.playlist.invalidate_cache();
                    }
                    last_transform = self.render_engine.transform();
                    last_diag_rows = diag_rows;
                    last_sub_rows = sub_rows;
                    last_term_w = cur_term_w;
                    last_sidebar_w = sidebar_w;
                    let (mut nl, ntw, nth) = self.calculate_contain_layout(
                        pipeline.source_width(),
                        pipeline.source_height(),
                        avail_w,
                        cur_video_h,
                    );
                    nl.pad_y += diag_rows;
                    last_layout = nl;
                    last_target_w = ntw;
                    last_target_h = nth;
                    pipeline.set_target_resolution(ntw, nth);
                    self.needs_paused_redraw = true;
                }

                if self.pending_seek_snap {
                    if let Some((frame_gen, mut frame)) =
                        pipeline.pop_video_frame_timeout(Duration::from_millis(50))
                    {
                        if frame_gen >= self.current_seek_gen {
                            self.pending_seek_snap = false;
                            self.needs_paused_redraw = false;
                            self.clock.seek_to(frame.pts);
                            self.osd_state.current_secs = frame.pts;
                            Self::save_raw_frame(&mut last_raw_frame, &frame);
                            self.render_engine.render_frame(
                                &mut frame,
                                &last_layout,
                                out_writer,
                            )?;
                        }
                    }
                } else if self.needs_paused_redraw {
                    self.needs_paused_redraw = false;
                    if let Some(ref raw) = last_raw_frame {
                        let mut frame_copy =
                            if raw.width != last_target_w || raw.height != last_target_h {
                                resize_rgb_bilinear(raw, last_target_w, last_target_h)
                            } else {
                                raw.clone()
                            };
                        self.render_engine.render_frame(
                            &mut frame_copy,
                            &last_layout,
                            out_writer,
                        )?;
                    }
                }
                let should_draw_paused_osd =
                    paused_dirty || last_paused_osd_draw.elapsed() >= Duration::from_millis(150);
                if should_draw_paused_osd {
                    last_paused_osd_draw = Instant::now();
                    let current_pts = pipeline
                        .current_audio_pts()
                        .unwrap_or_else(|| self.clock.current_time());
                    self.render_osd(avail_w, cur_term_h, current_pts, &pipeline, out_writer)?;
                    if let Some(sb) = self.playlist.render_if_needed(
                        cur_term_w,
                        cur_term_h,
                        path_str,
                        &self.settings,
                    ) {
                        out_writer.write_all(sb.as_bytes())?;
                    }
                    self.render_active_overlays(avail_w, cur_term_h, out_writer)?;
                    out_writer.flush()?;
                }
                thread::sleep(Duration::from_millis(25));
                continue;
            }

            // 3. 终端窗口尺寸变更、分屏开关或模式切换响应
            let (cur_term_w, cur_term_h) = terminal::size()?;
            let sidebar_w = self.playlist.sidebar_width(cur_term_w);
            let avail_w = cur_term_w.saturating_sub(sidebar_w).max(20);
            let diag_rows = self.non_kitty_diag_rows();
            let sub_rows = self.non_kitty_sub_rows(cur_term_h);
            let cur_video_h = match self.render_engine.current_mode() {
                RenderMode::Kitty => cur_term_h,
                _ => cur_term_h.saturating_sub(1 + diag_rows + sub_rows).max(1),
            };
            let transform_changed = self.render_engine.transform() != last_transform;
            if mode_changed
                || transform_changed
                || diag_rows != last_diag_rows
                || sub_rows != last_sub_rows
                || cur_term_w != last_term_w
                || sidebar_w != last_sidebar_w
                || cur_video_h != last_layout.term_h
            {
                if transform_changed
                    || diag_rows != last_diag_rows
                    || sub_rows != last_sub_rows
                    || sidebar_w != last_sidebar_w
                    || cur_term_w != last_term_w
                    || cur_video_h != last_layout.term_h
                {
                    write!(
                        out_writer,
                        "\x1b_Ga=d,d=A,q=2\x1b\\\x1b_Ga=d,d=a,q=2\x1b\\\x1b[2J"
                    )?;
                    self.osd_state.invalidate_kitty_layers();
                    self.subtitle_state.invalidate_cache();
                    self.playlist.invalidate_cache();
                }
                last_transform = self.render_engine.transform();
                last_diag_rows = diag_rows;
                last_sub_rows = sub_rows;
                last_term_w = cur_term_w;
                last_sidebar_w = sidebar_w;
                let (mut new_layout, new_target_w, new_target_h) = self.calculate_contain_layout(
                    pipeline.source_width(),
                    pipeline.source_height(),
                    avail_w,
                    cur_video_h,
                );
                new_layout.pad_y += diag_rows;
                last_layout = new_layout;
                last_target_w = new_target_w;
                last_target_h = new_target_h;
                pipeline.set_target_resolution(new_target_w, new_target_h);
            }

            // 4. 从后台有界队列提取预解码成品帧（超时 15ms，绝不阻塞 UI）
            let Some((frame_gen, mut frame)) =
                pipeline.pop_video_frame_timeout(Duration::from_millis(15))
            else {
                let is_seeking = self
                    .last_seek_at
                    .map_or(false, |t| t.elapsed() < Duration::from_millis(600));
                if !is_seeking && pipeline.is_eof() {
                    reached_eof = true;
                    break;
                }
                continue;
            };

            // 丢弃陈旧代数的残余帧
            if frame_gen < self.current_seek_gen {
                continue;
            }

            // 关键优化：Seek 后到达的首帧瞬态直刷（零等待、零丢帧、即刻呈现并对齐系统主时钟）
            if self.pending_seek_snap {
                self.pending_seek_snap = false;
                self.clock.seek_to(frame.pts);
                self.osd_state.current_secs = frame.pts;

                self.clock.record_rendered_frame();
                Self::save_raw_frame(&mut last_raw_frame, &frame);
                self.render_engine
                    .render_frame(&mut frame, &last_layout, out_writer)?;

                self.render_osd(avail_w, cur_term_h, frame.pts, &pipeline, out_writer)?;
                if let Some(sb) = self.playlist.render_if_needed(
                    cur_term_w,
                    cur_term_h,
                    path_str,
                    &self.settings,
                ) {
                    out_writer.write_all(sb.as_bytes())?;
                }
                self.render_active_overlays(avail_w, cur_term_h, out_writer)?;
                out_writer.flush()?;
                continue;
            }

            // 5. 帧调度：优先以硬件音频时钟为基准，无音频时回退至 CPU 绝对单调时钟
            let audio_pts = pipeline.current_audio_pts();
            let decision = self.schedule_frame_pts(frame.pts, audio_pts);

            match decision {
                SyncDecision::Drop => {
                    self.clock.evaluate_frame(frame.pts); // 累计丢帧统计
                    continue;
                }
                SyncDecision::Wait(dur) => {
                    // 对齐 MPV：按实际音画差值等待（上限 500ms），并以 10ms 为切片持续响应按键，绝不阻塞 Seek/暂停
                    let effective_dur = dur.min(Duration::from_millis(500));

                    let deadline = Instant::now() + effective_dur;
                    while Instant::now() < deadline {
                        let inner_mode_changed =
                            self.handle_input_events(&pipeline, path_str, out_writer)?;
                        if inner_mode_changed {
                            let (cw, ch) = terminal::size().unwrap_or((120, 40));
                            let sw = self.playlist.sidebar_width(cw);
                            let aw = cw.saturating_sub(sw).max(20);
                            let dr = self.non_kitty_diag_rows();
                            let sr = self.non_kitty_sub_rows(ch);
                            let cvh = match self.render_engine.current_mode() {
                                RenderMode::Kitty => ch,
                                _ => ch.saturating_sub(1 + dr + sr).max(1),
                            };
                            let (mut nl, ntw, nth) = self.calculate_contain_layout(
                                pipeline.source_width(),
                                pipeline.source_height(),
                                aw,
                                cvh,
                            );
                            nl.pad_y += dr;
                            last_diag_rows = dr;
                            last_sub_rows = sr;
                            last_term_w = cw;
                            last_sidebar_w = sw;
                            last_layout = nl;
                            last_target_w = ntw;
                            last_target_h = nth;
                            pipeline.set_target_resolution(ntw, nth);
                        }
                        if !self.running
                            || self.osd_state.paused
                            || self.pending_seek_snap
                            || self.pending_switch.is_some()
                        {
                            break;
                        }
                        let rem = deadline.saturating_duration_since(Instant::now());
                        if rem > Duration::from_millis(4) {
                            thread::sleep(
                                (rem - Duration::from_millis(2)).min(Duration::from_millis(10)),
                            );
                        } else if rem > Duration::from_micros(500) {
                            thread::yield_now();
                        }
                    }
                }
                SyncDecision::Render => {}
            }

            if !self.running || self.pending_switch.is_some() {
                break;
            }
            if self.pending_seek_snap {
                continue;
            }

            if let Some(interval) = min_frame_interval {
                if last_render_at.is_some_and(|t| t.elapsed() < interval) {
                    continue;
                }
            }
            last_render_at = Some(Instant::now());

            self.clock.record_rendered_frame();

            // 6. 渲染视频图像、OSD 状态栏与右侧播放列表侧边栏
            Self::save_raw_frame(&mut last_raw_frame, &frame);
            self.render_engine
                .render_frame(&mut frame, &last_layout, out_writer)?;

            let current_pts = audio_pts.unwrap_or(frame.pts);
            final_pts = current_pts;

            // A-B 片段无缝循环检测：到达 B 点时优先走 150MB/60s 内存缓冲无感回跳到 A 点
            if let (Some(a), Some(b)) = (self.ab_loop_a, self.ab_loop_b) {
                let cooldown_ok = self
                    .last_ab_jump_at
                    .map_or(true, |t| t.elapsed() >= Duration::from_millis(250));
                if current_pts >= b && cooldown_ok {
                    self.last_ab_jump_at = Some(Instant::now());
                    self.last_seek_at = Some(Instant::now());
                    self.current_seek_gen += 1;
                    self.pending_seek_snap = true;
                    self.clock.seek_to(a);
                    pipeline.seek(a, self.current_seek_gen, current_pts);
                }
            }
            self.render_osd(avail_w, cur_term_h, current_pts, &pipeline, out_writer)?;
            if let Some(sb) = self.playlist.render_if_needed(
                cur_term_w,
                cur_term_h,
                path_str,
                &self.settings,
            ) {
                out_writer.write_all(sb.as_bytes())?;
            }
            self.render_active_overlays(avail_w, cur_term_h, out_writer)?;
            out_writer.flush()?;
        }

        // 自然播到片尾时，等待音频输出缓冲区剩余尾音播完（上限 2 秒，同时响应按键退出）
        if reached_eof && self.running && self.pending_switch.is_none() && !self.osd_state.paused {
            let drain_deadline = std::time::Instant::now() + Duration::from_secs(2);
            while pipeline.audio_buffered_secs() > 0.02
                && std::time::Instant::now() < drain_deadline
            {
                if crossterm::event::poll(Duration::from_millis(20)).unwrap_or(false) {
                    if let Ok(crossterm::event::Event::Key(key)) = crossterm::event::read() {
                        if matches!(
                            key.code,
                            crossterm::event::KeyCode::Char('q')
                                | crossterm::event::KeyCode::Char('Q')
                        ) || (key.code == crossterm::event::KeyCode::Char('c')
                            && key
                                .modifiers
                                .contains(crossterm::event::KeyModifiers::CONTROL))
                        {
                            self.running = false;
                            break;
                        }
                    }
                }
            }
        }

        Ok((final_pts, duration, reached_eof))
    }

    fn save_raw_frame(dst: &mut Option<RgbFrame>, src: &RgbFrame) {
        if let Some(existing) = dst.as_mut() {
            existing.width = src.width;
            existing.height = src.height;
            existing.pts = src.pts;
            existing.data.clear();
            existing.data.extend_from_slice(&src.data);
        } else {
            *dst = Some(src.clone());
        }
    }

    fn i18n(&self) -> I18n {
        I18n(self.lang)
    }

    fn non_kitty_diag_rows(&self) -> u16 {
        if self.osd_state.show_stats && self.render_engine.current_mode() != RenderMode::Kitty {
            OsdState::NON_KITTY_DIAG_ROWS
        } else {
            0
        }
    }

    fn non_kitty_sub_rows(&self, term_h: u16) -> u16 {
        if self.subtitle_state.is_active()
            && self.render_engine.current_mode() != RenderMode::Kitty
            && term_h >= 6
        {
            2
        } else {
            0
        }
    }

    fn render_active_overlays<W: Write>(
        &self,
        avail_w: u16,
        cur_term_h: u16,
        out_writer: &mut W,
    ) -> Result<()> {
        if self.osd_state.show_help {
            let help_rows = self.settings.keymap.help_rows(self.lang);
            let help_str =
                OsdState::render_help_overlay(avail_w, cur_term_h, &help_rows, self.lang);
            out_writer.write_all(help_str.as_bytes())?;
        }
        if self.osd_state.show_lut_menu {
            let (items, active_idx) = self.render_engine.lut_list_items();
            let lut_str = OsdState::render_lut_overlay(
                avail_w,
                cur_term_h,
                &items,
                active_idx,
                self.osd_state.lut_cursor,
                self.lang,
            );
            out_writer.write_all(lut_str.as_bytes())?;
        }
        if self.subtitle_state.show_menu {
            let items = self.subtitle_state.menu_items(self.i18n());
            let sub_str = OsdState::render_sub_overlay(
                avail_w,
                cur_term_h,
                &items,
                self.subtitle_state.menu_cursor,
                self.lang,
            );
            out_writer.write_all(sub_str.as_bytes())?;
        }
        Ok(())
    }

    /// 严格遵循物理字符几何与 Contain 算法计算等比居中尺寸（自适应保留黑边，100% 杜绝裁切失真）
    fn calculate_contain_layout(
        &self,
        src_w: u32,
        src_h: u32,
        term_w: u16,
        video_term_h: u16,
    ) -> (Layout, u32, u32) {
        if src_w == 0 || src_h == 0 || term_w == 0 || video_term_h == 0 {
            let layout = Layout {
                render_cols: term_w,
                render_rows: video_term_h,
                pad_x: 0,
                pad_y: 0,
                term_w,
                term_h: video_term_h,
            };
            return (layout, 160, 90);
        }

        let transform = self.render_engine.transform();
        let (disp_w, disp_h) = transform.display_dimensions(src_w, src_h);
        let vid_aspect = (disp_w as f64) / (disp_h as f64);
        let max_cols = term_w as f64;
        let max_rows = video_term_h as f64;

        // 动态推导终端单元格的真实物理高宽比（cell_h / cell_w）
        // 在 Kitty/Ghostty 等现代终端中，若 window_size 可用则精确推导真实物理点阵比例；
        // 若不可用，默认取标准现代等宽字体的 1.8（绝非死板粗糙的 2.0）
        let font_aspect = if let Ok(ws) = crossterm::terminal::window_size() {
            if ws.columns > 0 && ws.rows > 0 && ws.width > 0 && ws.height > 0 {
                let cell_w = ws.width as f64 / ws.columns as f64;
                let cell_h = ws.height as f64 / ws.rows as f64;
                if cell_w > 0.0 && cell_h > 0.0 {
                    (cell_h / cell_w).clamp(1.4, 2.4)
                } else {
                    1.8
                }
            } else {
                1.8
            }
        } else {
            1.8
        };

        // 视口物理几何纵横比
        let term_aspect = max_cols / (max_rows * font_aspect);

        // 严格遵循 Aspect Ratio Contain（保持 16:9 原画比例，等比最大化铺满）：
        // 当视口偏宽时：高度必然 100% 顶满整个视口，pad_y 严格为 0，消灭上下多余黑边！
        // 当视口偏高时：宽度必然 100% 顶满整个视口，pad_x 严格为 0，消灭左右多余黑边！
        let (render_cols, render_rows, pad_x, pad_y) = if term_aspect >= vid_aspect {
            let r = video_term_h;
            let c_float = (max_rows * font_aspect * vid_aspect).round();
            let c = (c_float.clamp(2.0, max_cols) as u16).min(term_w);
            let px = term_w.saturating_sub(c) / 2;
            (c, r, px, 0)
        } else {
            let c = term_w;
            let r_float = (max_cols / (font_aspect * vid_aspect)).round();
            let r = (r_float.clamp(2.0, max_rows) as u16).min(video_term_h);
            let py = video_term_h.saturating_sub(r) / 2;
            (c, r, 0, py)
        };

        let layout = Layout {
            render_cols,
            render_rows,
            pad_x,
            pad_y,
            term_w,
            term_h: video_term_h,
        };

        let (disp_px_w, disp_px_h) = match self.render_engine.current_mode() {
            RenderMode::Kitty => {
                // 对齐 MPV：在 Kitty 协议模式下，终端具备 GPU 级别的双三次滤波硬件缩放。
                // 现代高清屏（1080p HiDPI / 2K / 4K）单字符物理宽度通常为 18~24 像素。
                // 严禁以 9px 严重低估导致 CPU 强行欠采样失真；确保保留足够的超采样细节，实现如 mpv 般的超清锐利画质
                let est_col_width = if let Ok(ws) = crossterm::terminal::window_size() {
                    if ws.columns > 0 && ws.width > 0 {
                        (ws.width / ws.columns).clamp(12, 48) as u32
                    } else {
                        18
                    }
                } else {
                    18
                };
                let viewport_px = render_cols as u32 * est_col_width;
                let raw_w = viewport_px.clamp(1280.min(disp_w), disp_w).max(2);
                let px_w = (raw_w & !1).max(2);
                let raw_h = ((px_w as f64) / vid_aspect).round() as u32;
                let px_h = (raw_h & !1).max(2);
                (px_w, px_h)
            }
            RenderMode::Sixel => {
                let est_col_width = if let Ok(ws) = crossterm::terminal::window_size() {
                    if ws.columns > 0 && ws.width > 0 {
                        (ws.width / ws.columns).clamp(8, 24) as u32
                    } else {
                        10
                    }
                } else {
                    10
                };
                let viewport_px = render_cols as u32 * est_col_width;
                let px_w = (viewport_px.clamp(640.min(disp_w), 1280.min(disp_w)) & !1).max(2);
                let px_h = (((px_w as f64 / vid_aspect).round() as u32) & !1).max(6);
                (px_w, px_h)
            }
            RenderMode::Sextant => {
                let px_w = ((render_cols as u32 * 2) & !1).max(2);
                let px_h = (render_rows as u32 * 3).max(3);
                (px_w, px_h)
            }
            RenderMode::HalfBlock => {
                let px_w = (render_cols as u32 & !1).max(2);
                let px_h = ((render_rows as u32 * 2) & !1).max(2);
                (px_w, px_h)
            }
            RenderMode::Braille => {
                let px_w = ((render_cols as u32 * 2) & !1).max(2);
                let px_h = ((render_rows as u32 * 4) & !3).max(4);
                (px_w, px_h)
            }
            RenderMode::Ascii => {
                let px_w = (render_cols as u32 & !1).max(2);
                let px_h = (render_rows as u32 & !1).max(2);
                (px_w, px_h)
            }
            _ => {
                let px_w = (render_cols as u32 & !1).max(2);
                let px_h = ((render_rows as u32 * 2) & !1).max(2);
                (px_w, px_h)
            }
        };

        let (target_px_w, target_px_h) = if transform.rotation.swaps_dimensions() {
            (disp_px_h, disp_px_w)
        } else {
            (disp_px_w, disp_px_h)
        };

        (layout, target_px_w, target_px_h)
    }

    /// 帧调度决策（音频主时钟优先，无音频时使用单调 CPU 壁钟）
    fn schedule_frame_pts(&mut self, frame_pts: f64, audio_pts: Option<f64>) -> SyncDecision {
        if let Some(a_pts) = audio_pts {
            let diff = frame_pts - a_pts;
            // 音画相差超过 3 秒时回退到 CPU 单调时钟按正常倍速稳步调度，绝不无限制狂飙
            if diff.abs() > 3.0 {
                return self.clock.evaluate_frame(frame_pts);
            }
            // 画面落后音频超过 50ms：丢帧追赶音频
            if diff < -0.050 {
                return SyncDecision::Drop;
            }
            // 画面超前音频超过 3ms：按倍速换算真实墙钟等待时长，绝不放任倍速脱缰
            if diff > 0.003 {
                let wall_wait = diff / self.speed.max(0.25);
                return SyncDecision::Wait(
                    Duration::from_secs_f64(wall_wait).min(Duration::from_millis(500)),
                );
            }
            // 准时渲染
            SyncDecision::Render
        } else {
            // 回退到 CPU 单调时钟
            self.clock.evaluate_frame(frame_pts)
        }
    }

    /// 排空键盘事件并响应播放控制
    fn handle_input_events<W: Write>(
        &mut self,
        pipeline: &PlaybackPipeline,
        current_url: &str,
        writer: &mut W,
    ) -> Result<bool> {
        let mut mode_changed = false;

        if self.subtitle_state.show_menu {
            let keys = drain_raw_keys(Duration::from_millis(1))?;
            let items = self.subtitle_state.menu_items(self.i18n());
            let total = items.len();
            for key in keys {
                use crossterm::event::KeyCode;
                match key.code {
                    KeyCode::Esc | KeyCode::Char('S') => {
                        self.subtitle_state.show_menu = false;
                        self.needs_paused_redraw = true;
                        self.osd_state.invalidate_kitty_layers();
                        self.subtitle_state.invalidate_cache();
                        self.playlist.invalidate_cache();
                        write!(
                            writer,
                            "\x1b_Ga=d,d=A,q=2\x1b\\\x1b_Ga=d,d=a,q=2\x1b\\\x1b[2J"
                        )?;
                        writer.flush()?;
                        break;
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        if total > 0 {
                            self.subtitle_state.menu_cursor =
                                if self.subtitle_state.menu_cursor == 0 {
                                    total - 1
                                } else {
                                    self.subtitle_state.menu_cursor - 1
                                };
                        }
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if total > 0 {
                            self.subtitle_state.menu_cursor =
                                (self.subtitle_state.menu_cursor + 1) % total;
                        }
                    }
                    KeyCode::Enter => {
                        let idx = self.subtitle_state.menu_cursor;
                        self.subtitle_state.show_menu = false;
                        self.needs_paused_redraw = true;
                        self.osd_state.invalidate_kitty_layers();
                        self.subtitle_state.invalidate_cache();
                        self.playlist.invalidate_cache();
                        write!(
                            writer,
                            "\x1b_Ga=d,d=A,q=2\x1b\\\x1b_Ga=d,d=a,q=2\x1b\\\x1b[2J"
                        )?;
                        writer.flush()?;
                        if idx == 0 {
                            self.subtitle_state.disable_track();
                            self.osd_state.trigger_notice(self.i18n().sub_disabled_notice());
                        } else if idx == 1 {
                            self.osd_state.sub_path_input = Some(String::new());
                        } else {
                            match self.subtitle_state.select_track(idx - 2) {
                                Ok(count) => {
                                    let name = self
                                        .subtitle_state
                                        .active_track_name()
                                        .unwrap_or_default();
                                    self.osd_state.trigger_notice(
                                        self.i18n().sub_loaded_notice(&name, count),
                                    );
                                }
                                Err(err) => {
                                    log::warn!("加载外挂字幕失败: {:?}", err);
                                    self.osd_state.trigger_notice(err.format_message(self.i18n()));
                                }
                            }
                        }
                        break;
                    }
                    _ => {}
                }
            }
            return Ok(false);
        }

        if self.osd_state.show_lut_menu {
            let keys = drain_raw_keys(Duration::from_millis(1))?;
            let (items, _) = self.render_engine.lut_list_items();
            let total = items.len();
            for key in keys {
                use crossterm::event::KeyCode;
                match key.code {
                    KeyCode::Esc | KeyCode::Char('C') => {
                        self.osd_state.show_lut_menu = false;
                        self.needs_paused_redraw = true;
                        self.osd_state.invalidate_kitty_layers();
                        write!(
                            writer,
                            "\x1b_Ga=d,d=A,q=2\x1b\\\x1b_Ga=d,d=a,q=2\x1b\\\x1b[2J"
                        )?;
                        writer.flush()?;
                        break;
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        if total > 0 {
                            self.osd_state.lut_cursor = if self.osd_state.lut_cursor == 0 {
                                total - 1
                            } else {
                                self.osd_state.lut_cursor - 1
                            };
                        }
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if total > 0 {
                            self.osd_state.lut_cursor = (self.osd_state.lut_cursor + 1) % total;
                        }
                    }
                    KeyCode::Enter => {
                        let idx = self.osd_state.lut_cursor;
                        self.osd_state.show_lut_menu = false;
                        self.osd_state.invalidate_kitty_layers();
                        write!(
                            writer,
                            "\x1b_Ga=d,d=A,q=2\x1b\\\x1b_Ga=d,d=a,q=2\x1b\\\x1b[2J"
                        )?;
                        writer.flush()?;
                        match self.render_engine.select_filter_index(idx) {
                            Ok((label, hue, is_original)) => {
                                self.needs_paused_redraw = true;
                                self.osd_state.filter_label = if is_original {
                                    None
                                } else {
                                    Some(label.clone())
                                };
                                self.osd_state.trigger_filter(label, hue);
                            }
                            Err(err) => {
                                log::warn!("加载外部 .cube LUT 失败: {}", err);
                                self.osd_state.trigger_notice(self.i18n().notice_lut_failed());
                            }
                        }
                        break;
                    }
                    _ => {}
                }
            }
            return Ok(false);
        }

        if self.osd_state.goto_input.is_some() {
            let keys = drain_raw_keys(Duration::from_millis(1))?;
            for key in keys {
                use crossterm::event::KeyCode;
                match key.code {
                    KeyCode::Esc => {
                        self.osd_state.goto_input = None;
                        self.needs_paused_redraw = true;
                        break;
                    }
                    KeyCode::Enter => {
                        if let Some(buf) = self.osd_state.goto_input.take() {
                            if let Some(secs) = parse_time_input(&buf) {
                                let max_target = (pipeline.duration() - 0.5).max(0.0);
                                let target = secs.clamp(0.0, max_target);
                                self.last_seek_at = Some(Instant::now());
                                self.current_seek_gen += 1;
                                self.pending_seek_snap = true;
                                self.clock.seek_to(target);
                                let _ = pipeline.seek(target, self.current_seek_gen, target);
                                self.osd_state.current_secs = target;
                                self.osd_state.trigger_seek(0);
                            } else {
                                self.osd_state
                                    .trigger_notice(self.i18n().notice_invalid_time());
                            }
                            self.needs_paused_redraw = true;
                        }
                        break;
                    }
                    KeyCode::Backspace => {
                        if let Some(buf) = &mut self.osd_state.goto_input {
                            buf.pop();
                        }
                    }
                    KeyCode::Char(c) if c.is_ascii_digit() || c == ':' || c == '.' => {
                        if let Some(buf) = &mut self.osd_state.goto_input {
                            if buf.len() < 12 {
                                buf.push(c);
                            }
                        }
                    }
                    _ => {}
                }
            }
            return Ok(false);
        }

        if self.pending_sub_drop.is_some() {
            let keys = drain_raw_keys(Duration::from_millis(1))?;
            for key in keys {
                use crossterm::event::KeyCode;
                match key.code {
                    KeyCode::Enter | KeyCode::Char('y') | KeyCode::Char('Y') => {
                        if let Some(path) = self.pending_sub_drop.take() {
                            self.osd_state.sub_confirm_prompt = None;
                            self.load_external_subtitle(&path);
                        }
                        break;
                    }
                    KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('N') => {
                        self.pending_sub_drop = None;
                        self.osd_state.sub_confirm_prompt = None;
                        self.needs_paused_redraw = true;
                        self.osd_state.trigger_notice(self.i18n().sub_drop_cancelled());
                        break;
                    }
                    _ => {}
                }
            }
            return Ok(false);
        }

        if self.osd_state.sub_path_input.is_some() {
            let (keys, pastes) = drain_raw_inputs(Duration::from_millis(1))?;
            for pasted in pastes {
                if let Some(buf) = &mut self.osd_state.sub_path_input {
                    let clean = pasted.trim();
                    if !clean.is_empty() && buf.len() + clean.len() <= 512 {
                        buf.push_str(clean);
                    }
                }
            }
            for key in keys {
                use crossterm::event::KeyCode;
                match key.code {
                    KeyCode::Esc => {
                        self.osd_state.sub_path_input = None;
                        self.needs_paused_redraw = true;
                        break;
                    }
                    KeyCode::Enter => {
                        if let Some(buf) = self.osd_state.sub_path_input.take() {
                            if let Some(path) = parse_single_path_input(&buf) {
                                self.load_external_subtitle(&path);
                            } else {
                                self.osd_state.trigger_notice(self.i18n().sub_enter_valid_path());
                            }
                            self.needs_paused_redraw = true;
                        }
                        break;
                    }
                    KeyCode::Backspace => {
                        if let Some(buf) = &mut self.osd_state.sub_path_input {
                            buf.pop();
                        }
                    }
                    KeyCode::Char(c) if !c.is_control() => {
                        if let Some(buf) = &mut self.osd_state.sub_path_input {
                            if buf.len() < 512 {
                                buf.push(c);
                            }
                        }
                    }
                    _ => {}
                }
            }
            return Ok(false);
        }

        let (actions, dropped) = drain_actions(Duration::from_millis(1), &self.settings.keymap)?;

        if !dropped.media_paths.is_empty() {
            let count = dropped.media_paths.len();
            for path in dropped.media_paths {
                self.playlist.queue.push(PlaylistEntry::from_path_or_url(
                    path.to_string_lossy().to_string(),
                    None,
                ));
            }
            if count == 1 {
                self.osd_state.trigger_notice(self.i18n().notice_drop_one());
            } else {
                self.osd_state.trigger_notice(self.i18n().notice_drop_many());
            }
        }
        if let Some(sub_path) = dropped.subtitle_paths.into_iter().next() {
            let name = sub_path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| sub_path.display().to_string());
            self.pending_sub_drop = Some(sub_path);
            self.osd_state.sub_confirm_prompt = Some(name);
            self.needs_paused_redraw = true;
        }

        for action in actions {
            match action {
                PlayerAction::Quit => {
                    self.running = false;
                    return Ok(false);
                }
                PlayerAction::BackOrClose => {
                    if self.playlist.visible {
                        self.playlist.visible = false;
                        self.playlist.invalidate_cache();
                        self.needs_paused_redraw = true;
                        let (cw, ch) = terminal::size().unwrap_or((120, 40));
                        if self.playlist.sidebar_width(cw) == 0 && ch > 0 {
                            write!(
                                writer,
                                "\x1b_Ga=d,d=A,q=2\x1b\\\x1b_Ga=d,d=a,q=2\x1b\\\x1b[2J"
                            )?;
                            self.osd_state.invalidate_kitty_layers();
                            self.subtitle_state.invalidate_cache();
                            writer.flush()?;
                        }
                    } else if self.subtitle_state.show_menu {
                        self.subtitle_state.show_menu = false;
                        self.needs_paused_redraw = true;
                        self.osd_state.invalidate_kitty_layers();
                        self.subtitle_state.invalidate_cache();
                        self.playlist.invalidate_cache();
                        write!(
                            writer,
                            "\x1b_Ga=d,d=A,q=2\x1b\\\x1b_Ga=d,d=a,q=2\x1b\\\x1b[2J"
                        )?;
                        writer.flush()?;
                    } else if self.osd_state.show_help {
                        self.osd_state.show_help = false;
                        self.needs_paused_redraw = true;
                        self.osd_state.invalidate_kitty_layers();
                        write!(
                            writer,
                            "\x1b_Ga=d,d=A,q=2\x1b\\\x1b_Ga=d,d=a,q=2\x1b\\\x1b[2J"
                        )?;
                        writer.flush()?;
                    } else if self.osd_state.show_stats {
                        self.osd_state.show_stats = false;
                        self.needs_paused_redraw = true;
                    } else if self.osd_state.show_bottom_bar {
                        self.osd_state.show_bottom_bar = false;
                    } else if self.osd_state.active_popup.is_some() && !self.osd_state.paused {
                        self.osd_state.active_popup = None;
                    }
                }
                PlayerAction::TogglePlaylist => {
                    let vis = self.playlist.toggle_visible();
                    self.needs_paused_redraw = true;
                    if !vis {
                        let (cw, _) = terminal::size().unwrap_or((120, 40));
                        if self.playlist.sidebar_width(cw) == 0 {
                            write!(
                                writer,
                                "\x1b_Ga=d,d=A,q=2\x1b\\\x1b_Ga=d,d=a,q=2\x1b\\\x1b[2J"
                            )?;
                            self.osd_state.invalidate_kitty_layers();
                            self.subtitle_state.invalidate_cache();
                            writer.flush()?;
                        }
                    }
                    self.osd_state
                        .trigger_notice(self.i18n().notice_playlist_toggled(vis));
                }
                PlayerAction::PlaylistUp => {
                    if self.playlist.visible {
                        self.playlist.move_cursor(-1);
                    }
                }
                PlayerAction::PlaylistDown => {
                    if self.playlist.visible {
                        self.playlist.move_cursor(1);
                    }
                }
                PlayerAction::PlaylistTabPrev => {
                    if self.playlist.visible {
                        self.playlist.cycle_tab(false);
                    }
                }
                PlayerAction::PlaylistTabNext => {
                    if self.playlist.visible {
                        self.playlist.cycle_tab(true);
                    }
                }
                PlayerAction::PlaylistTabSelect(idx) => {
                    if self.playlist.visible {
                        self.playlist.switch_tab(PlaylistTab::from_index(idx));
                    }
                }
                PlayerAction::PlaylistPlaySelected => {
                    if self.playlist.visible {
                        if let Some((_, entry)) = self.playlist.activate_selected() {
                            self.pending_switch = Some(entry);
                            return Ok(false);
                        }
                    }
                }
                PlayerAction::PlaylistRemoveSelected => {
                    if self.playlist.visible {
                        self.playlist.remove_selected();
                    }
                }
                PlayerAction::ToggleFavorite => {
                    let (target_url, target_title) = self.playlist.favorite_target(current_url);
                    let added = FavoritesManager::toggle(&target_url, target_title.as_deref());
                    self.playlist.refresh_caches();
                    self.osd_state.trigger_notice(if added {
                        self.i18n().tr("notice.fav_added")
                    } else {
                        self.i18n().tr("notice.fav_removed")
                    });
                }
                PlayerAction::ToggleAutoNext => {
                    self.settings.loop_mode = self.settings.loop_mode.next();
                    self.settings.auto_next = self.settings.loop_mode != LoopMode::StopAtEnd;
                    let _ = self.settings.save();
                    let msg = match self.settings.loop_mode {
                        LoopMode::StopAtEnd => self.i18n().tr("notice.loop_mode_stop"),
                        LoopMode::Sequential => self.i18n().tr("notice.loop_mode_seq"),
                        LoopMode::LoopPlaylist => self.i18n().tr("notice.loop_mode_all"),
                        LoopMode::LoopSingle => self.i18n().tr("notice.loop_mode_one"),
                    };
                    self.osd_state.trigger_notice(msg);
                }
                PlayerAction::NextTrack => {
                    if let Some((_, entry)) = self.playlist.step_track(1) {
                        self.pending_switch = Some(entry);
                        return Ok(false);
                    } else {
                        self.osd_state.trigger_notice(self.i18n().tr("notice.last_track"));
                    }
                }
                PlayerAction::PrevTrack => {
                    if let Some((_, entry)) = self.playlist.step_track(-1) {
                        self.pending_switch = Some(entry);
                        return Ok(false);
                    } else {
                        self.osd_state.trigger_notice(self.i18n().tr("notice.first_track"));
                    }
                }
                PlayerAction::TogglePause => {
                    self.osd_state.paused = !self.osd_state.paused;
                    pipeline.set_paused(self.osd_state.paused);
                    if self.osd_state.paused {
                        self.clock.pause();
                    } else {
                        self.clock.resume();
                    }
                    self.osd_state.trigger_pause(self.osd_state.paused);
                }
                PlayerAction::ToggleHwdec => {
                    let cur = pipeline.decode_label();
                    let next_mode = if cur.starts_with("H/W") {
                        crate::config::HwdecMode::No
                    } else {
                        crate::config::HwdecMode::Auto
                    };
                    let cur_pts = pipeline
                        .current_audio_pts()
                        .unwrap_or_else(|| self.clock.current_time());
                    self.current_seek_gen += 1;
                    self.pending_seek_snap = true;
                    self.config.hwdec = Some(next_mode);
                    self.config.no_hwaccel = next_mode == crate::config::HwdecMode::No;
                    let saved_ok = if !self.config.cli_hwdec_override {
                        self.settings.hwdec = next_mode;
                        self.settings.save().is_ok()
                    } else {
                        true
                    };
                    pipeline.switch_hwdec(next_mode, cur_pts, self.current_seek_gen);
                    let notice = match (next_mode, self.config.cli_hwdec_override, saved_ok) {
                        (crate::config::HwdecMode::No, false, true) => {
                            self.i18n().tr("notice.hwdec_sw_saved")
                        }
                        (crate::config::HwdecMode::No, false, false) => {
                            self.i18n().tr("notice.hwdec_sw_save_err")
                        }
                        (crate::config::HwdecMode::No, true, _) => {
                            self.i18n().tr("notice.hwdec_sw_temp")
                        }
                        (_, false, true) => self.i18n().tr("notice.hwdec_hw_saved"),
                        (_, false, false) => self.i18n().tr("notice.hwdec_hw_save_err"),
                        (_, true, _) => self.i18n().tr("notice.hwdec_hw_temp"),
                    };
                    self.osd_state.trigger_notice(notice);
                }
                PlayerAction::CycleRenderMode => {
                    let new_mode = self.render_engine.cycle_mode(writer);
                    self.osd_state.kitty_shm = self.render_engine.is_kitty_shm_enabled();
                    self.osd_state.mode = new_mode;
                    mode_changed = true;
                    self.needs_paused_redraw = true;
                    log::info!("切换渲染模式至: {:?}", new_mode);
                    self.osd_state.trigger_mode(new_mode);

                    // 彻底清除终端中可能残留的 Kitty GPU 贴图纹理与全屏内容，防止图层遮挡
                    self.osd_state.invalidate_kitty_layers();
                    self.subtitle_state.invalidate_cache();
                    write!(
                        writer,
                        "\x1b_Ga=d,d=A,q=2\x1b\\\x1b_Ga=d,d=a,q=2\x1b\\\x1b[2J\x1b[1;1H\x1b[3J"
                    )?;
                    writer.flush()?;
                }
                PlayerAction::CycleColorFilter => {
                    let (label, hue, is_original) = self.render_engine.cycle_filter();
                    self.needs_paused_redraw = true;
                    self.osd_state.filter_label = if is_original {
                        None
                    } else {
                        Some(label.clone())
                    };
                    self.osd_state.trigger_filter(label, hue);
                }
                PlayerAction::ToggleLutMenu => {
                    self.osd_state.show_lut_menu = !self.osd_state.show_lut_menu;
                    if self.osd_state.show_lut_menu {
                        self.osd_state.show_help = false;
                        self.subtitle_state.show_menu = false;
                        let (_, active_idx) = self.render_engine.lut_list_items();
                        self.osd_state.lut_cursor = active_idx;
                    } else {
                        self.needs_paused_redraw = true;
                        self.osd_state.invalidate_kitty_layers();
                        self.subtitle_state.invalidate_cache();
                        self.playlist.invalidate_cache();
                        write!(
                            writer,
                            "\x1b_Ga=d,d=A,q=2\x1b\\\x1b_Ga=d,d=a,q=2\x1b\\\x1b[2J"
                        )?;
                        writer.flush()?;
                    }
                }
                PlayerAction::ToggleSubtitles => {
                    if self.subtitle_state.tracks.is_empty() {
                        self.osd_state.trigger_notice(self.i18n().sub_none_detected());
                    } else if self.subtitle_state.is_active() {
                        self.subtitle_state.disable_track();
                        self.needs_paused_redraw = true;
                        self.osd_state.trigger_notice(self.i18n().sub_disabled_notice());
                    } else {
                        let idx = self.subtitle_state.active_track.unwrap_or(0);
                        match self.subtitle_state.select_track(idx) {
                            Ok(count) => {
                                self.needs_paused_redraw = true;
                                let name = self
                                    .subtitle_state
                                    .active_track_name()
                                    .unwrap_or_default();
                                self.osd_state
                                    .trigger_notice(self.i18n().sub_loaded_notice(&name, count));
                            }
                            Err(err) => {
                                self.osd_state
                                    .trigger_notice(err.format_message(self.i18n()));
                            }
                        }
                    }
                }
                PlayerAction::ToggleSubMenu => {
                    self.subtitle_state.show_menu = !self.subtitle_state.show_menu;
                    if self.subtitle_state.show_menu {
                        self.osd_state.show_help = false;
                        self.osd_state.show_lut_menu = false;
                        self.subtitle_state.menu_cursor = if self.subtitle_state.is_active() {
                            self.subtitle_state.active_track.map_or(0, |i| i + 2)
                        } else {
                            0
                        };
                    } else {
                        self.needs_paused_redraw = true;
                        self.osd_state.invalidate_kitty_layers();
                        self.subtitle_state.invalidate_cache();
                        self.playlist.invalidate_cache();
                        write!(
                            writer,
                            "\x1b_Ga=d,d=A,q=2\x1b\\\x1b_Ga=d,d=a,q=2\x1b\\\x1b[2J"
                        )?;
                        writer.flush()?;
                    }
                }
                PlayerAction::SubDelay(delta) => {
                    self.apply_sub_delay_delta(delta);
                }
                PlayerAction::SubDelayEarlier => {
                    let step = self.settings.sub_delay_step as f64;
                    self.apply_sub_delay_delta(-step);
                }
                PlayerAction::SubDelayLater => {
                    let step = self.settings.sub_delay_step as f64;
                    self.apply_sub_delay_delta(step);
                }
                PlayerAction::AdjustFilterHue(delta) => {
                    let (label, hue) = self.render_engine.adjust_filter_hue(delta as f32);
                    self.needs_paused_redraw = true;
                    self.osd_state.filter_label = Some(label.clone());
                    self.osd_state.trigger_filter(label, Some(hue));
                }
                PlayerAction::Rotate(delta) => {
                    let tf = self.render_engine.rotate_by(delta);
                    self.needs_paused_redraw = true;
                    self.osd_state.transform_label = if tf.is_identity() {
                        None
                    } else {
                        Some(tf.label(self.lang))
                    };
                    self.osd_state
                        .trigger_notice(self.i18n().notice_rotation(&tf.label(self.lang)));
                }
                PlayerAction::ToggleFlipH => {
                    let tf = self.render_engine.toggle_flip_h();
                    self.needs_paused_redraw = true;
                    self.osd_state.transform_label = if tf.is_identity() {
                        None
                    } else {
                        Some(tf.label(self.lang))
                    };
                    let msg = self
                        .i18n()
                        .tr_fmt("notice.flip_h", &[("label", &tf.label(self.lang))]);
                    self.osd_state.trigger_notice(msg);
                }
                PlayerAction::ToggleFlipV => {
                    let tf = self.render_engine.toggle_flip_v();
                    self.needs_paused_redraw = true;
                    self.osd_state.transform_label = if tf.is_identity() {
                        None
                    } else {
                        Some(tf.label(self.lang))
                    };
                    let msg = self
                        .i18n()
                        .tr_fmt("notice.flip_v", &[("label", &tf.label(self.lang))]);
                    self.osd_state.trigger_notice(msg);
                }
                PlayerAction::ToggleOsd => {
                    self.osd_state.toggle_stats();
                    if !self.osd_state.show_stats {
                        self.needs_paused_redraw = true;
                    }
                }
                PlayerAction::ToggleBottomBar => {
                    self.osd_state.toggle_bottom_bar();
                }
                PlayerAction::ToggleHelp => {
                    self.osd_state.show_help = !self.osd_state.show_help;
                    if !self.osd_state.show_help {
                        self.needs_paused_redraw = true;
                        self.osd_state.invalidate_kitty_layers();
                        write!(
                            writer,
                            "\x1b_Ga=d,d=A,q=2\x1b\\\x1b_Ga=d,d=a,q=2\x1b\\\x1b[2J"
                        )?;
                        writer.flush()?;
                    }
                }
                PlayerAction::ResetState => {
                    self.render_engine.reset_filter();
                    self.osd_state.filter_label = None;
                    self.render_engine.set_transform(self.default_transform);
                    self.osd_state.transform_label = if self.default_transform.is_identity() {
                        None
                    } else {
                        Some(self.default_transform.label(self.lang))
                    };
                    self.speed = 1.0;
                    self.clock.set_speed(1.0);
                    pipeline.set_speed(1.0);
                    self.osd_state.speed = 1.0;
                    self.ab_loop_a = None;
                    self.ab_loop_b = None;
                    self.osd_state.ab_loop = (None, None);
                    self.needs_paused_redraw = true;
                    self.osd_state.trigger_notice(self.i18n().tr("notice.reset"));
                }
                PlayerAction::GotoTime => {
                    self.osd_state.goto_input = Some(String::new());
                    self.needs_paused_redraw = true;
                }
                PlayerAction::AbLoop => {
                    let cur = pipeline
                        .current_audio_pts()
                        .unwrap_or_else(|| self.clock.current_time());
                    match (self.ab_loop_a, self.ab_loop_b) {
                        (None, _) => {
                            self.ab_loop_a = Some(cur);
                            self.ab_loop_b = None;
                            self.osd_state.ab_loop = (Some(cur), None);
                            self.osd_state.trigger_ab_loop(Some(cur), None);
                        }
                        (Some(a), None) => {
                            if cur > a + 0.2 {
                                self.ab_loop_b = Some(cur);
                                self.osd_state.ab_loop = (Some(a), Some(cur));
                                self.osd_state.trigger_ab_loop(Some(a), Some(cur));
                            } else {
                                self.osd_state
                                    .trigger_notice(self.i18n().notice_ab_need_b_gt_a());
                            }
                        }
                        (Some(_), Some(_)) => {
                            self.ab_loop_a = None;
                            self.ab_loop_b = None;
                            self.osd_state.ab_loop = (None, None);
                            self.osd_state.trigger_ab_loop(None, None);
                        }
                    }
                }
                PlayerAction::AdjustSpeed(delta) => {
                    let next = apply_speed_delta(self.speed, delta as f64);
                    self.speed = next;
                    self.clock.set_speed(next);
                    pipeline.set_speed(next);
                    self.osd_state.speed = next;
                    self.osd_state.trigger_speed(next);
                }
                PlayerAction::SetSpeed(target) => {
                    let next = (target as f64).clamp(0.20, 4.00);
                    self.speed = next;
                    self.clock.set_speed(next);
                    pipeline.set_speed(next);
                    self.osd_state.speed = next;
                    self.osd_state.trigger_speed(next);
                }
                PlayerAction::SpeedUp => {
                    let next = apply_speed_delta(self.speed, self.settings.speed_step as f64);
                    self.speed = next;
                    self.clock.set_speed(next);
                    pipeline.set_speed(next);
                    self.osd_state.speed = next;
                    self.osd_state.trigger_speed(next);
                }
                PlayerAction::SpeedDown => {
                    let next = apply_speed_delta(self.speed, -(self.settings.speed_step as f64));
                    self.speed = next;
                    self.clock.set_speed(next);
                    pipeline.set_speed(next);
                    self.osd_state.speed = next;
                    self.osd_state.trigger_speed(next);
                }
                PlayerAction::SpeedReset => {
                    self.speed = 1.0;
                    self.clock.set_speed(1.0);
                    pipeline.set_speed(1.0);
                    self.osd_state.speed = 1.0;
                    self.osd_state.trigger_speed(1.0);
                }
                PlayerAction::AdjustVolume(delta) => {
                    let next = (pipeline.volume() + delta).clamp(0.0, 2.0);
                    pipeline.set_volume(next);
                    self.osd_state.volume = next;
                    self.osd_state.trigger_volume(delta);
                }
                PlayerAction::ToggleMute => {
                    pipeline.toggle_mute();
                    self.osd_state.muted = pipeline.is_muted();
                    self.osd_state.trigger_mute(self.osd_state.muted);
                }
                PlayerAction::Seek(delta_secs) => {
                    let current = pipeline
                        .current_audio_pts()
                        .unwrap_or_else(|| self.clock.current_time());
                    let max_target = (pipeline.duration() - 0.5).max(0.0);
                    let target = (current + delta_secs as f64).clamp(0.0, max_target);
                    self.last_seek_at = Some(Instant::now());
                    self.osd_state.trigger_seek(delta_secs);
                    self.current_seek_gen += 1;
                    self.pending_seek_snap = true;
                    self.clock.seek_to(target);
                    let hit_cache = pipeline.seek(target, self.current_seek_gen, current);
                    if hit_cache {
                        log::info!(
                            "跳转命中双向内存缓存（前向/后向免断流），执行零延迟纯内存跳转至 {:.2}s",
                            target
                        );
                    }
                }
                PlayerAction::None => {}
            }
        }
        Ok(mode_changed)
    }

    fn render_osd<W: Write>(
        &mut self,
        term_w: u16,
        term_h: u16,
        current_pts: f64,
        pipeline: &PlaybackPipeline,
        writer: &mut W,
    ) -> Result<()> {
        let (buf_secs, buf_bytes) = pipeline.buffer_stats(current_pts);
        self.osd_state.current_secs = current_pts;
        self.osd_state.buffered_secs = buf_secs;
        self.osd_state.buffered_bytes = buf_bytes;
        self.osd_state.fps = self.clock.fps();
        self.osd_state.dropped_frames = self.clock.dropped_frames();
        self.osd_state.decode_label = pipeline.decode_label();
        self.osd_state.mode = self.render_engine.current_mode();
        if let Ok(ws) = terminal::window_size() {
            if ws.columns > 0 && ws.rows > 0 && ws.width > 0 && ws.height > 0 {
                self.osd_state.cell_px = (
                    (ws.width / ws.columns).clamp(6, 48),
                    (ws.height / ws.rows).clamp(12, 96),
                );
            }
        }

        if let Some(content) =
            self.osd_state
                .render_with_pixel(term_w, term_h, Some(&mut self.pixel_font))
        {
            if content.contains("\x1b[2K") {
                self.playlist.invalidate_cache();
            }
            write!(writer, "{content}")?;
            if self.osd_state.just_cleared_toast && self.osd_state.paused {
                self.needs_paused_redraw = true;
            }
        }

        self.render_subtitles(term_w, term_h, current_pts, writer)?;

        Ok(())
    }

    fn load_external_subtitle(&mut self, path: &std::path::Path) {
        match self.subtitle_state.load_external_track(path) {
            Ok(count) => {
                self.needs_paused_redraw = true;
                let name = self
                    .subtitle_state
                    .active_track_name()
                    .unwrap_or_default();
                self.osd_state
                    .trigger_notice(self.i18n().sub_loaded_notice(&name, count));
            }
            Err(err) => {
                log::warn!("加载外挂字幕失败: {:?}", err);
                self.osd_state.trigger_notice(err.format_message(self.i18n()));
            }
        }
    }

    fn apply_sub_delay_delta(&mut self, delta: f64) {
        let next = ((self.subtitle_state.delay_secs + delta) * 1000.0).round() / 1000.0;
        self.subtitle_state.delay_secs = next.clamp(-60.0, 60.0);
        self.subtitle_state.invalidate_cache();
        let ms = (self.subtitle_state.delay_secs * 1000.0).round() as i64;
        self.osd_state
            .trigger_notice(self.i18n().sub_delay_notice(self.subtitle_state.delay_secs, ms));
    }

    /// 按当前视频 PTS 渲染外挂字幕；无字幕或与上一帧内容一致时零开销跳过
    fn render_subtitles<W: Write>(
        &mut self,
        avail_w: u16,
        term_h: u16,
        pts_secs: f64,
        writer: &mut W,
    ) -> Result<()> {
        if !self.subtitle_state.is_active() {
            if self.subtitle_state.kitty_visible {
                write!(writer, "\x1b_Ga=d,d=I,i={KITTY_SUBTITLE_ID},q=2\x1b\\")?;
                self.subtitle_state.kitty_visible = false;
            }
            if let Some((r1, r2)) = self.subtitle_state.text_visible_rows.take() {
                write!(writer, "\x1b[0m\x1b[{r1};1H\x1b[2K\x1b[{r2};1H\x1b[2K")?;
                self.playlist.invalidate_cache();
            }
            self.subtitle_state.last_rendered = None;
            return Ok(());
        }

        let mode = self.render_engine.current_mode();
        let bottom_row = term_h.saturating_sub(1).max(2);
        let max_cols = if mode == RenderMode::Kitty {
            let cw = self.osd_state.cell_px.0.max(6) as f32;
            let avail_px = (avail_w.saturating_sub(4) as f32) * cw;
            let cols = ((avail_px / self.settings.sub_font_size.max(16.0)) * 2.0).floor() as usize;
            cols.clamp(12, avail_w.saturating_sub(4).max(12) as usize)
        } else {
            avail_w.saturating_sub(4).max(12) as usize
        };

        let lines = self
            .subtitle_state
            .active_lines(pts_secs, max_cols, 2)
            .unwrap_or_default();
        let key = SubtitleRenderKey {
            lines: lines.clone(),
            mode,
            avail_w,
            term_h,
            bottom_row,
        };
        if self.subtitle_state.last_rendered.as_ref() == Some(&key) {
            return Ok(());
        }
        self.subtitle_state.last_rendered = Some(key);

        if lines.is_empty() {
            if self.subtitle_state.kitty_visible {
                write!(writer, "\x1b_Ga=d,d=I,i={KITTY_SUBTITLE_ID},q=2\x1b\\")?;
                self.subtitle_state.kitty_visible = false;
            }
            if let Some((r1, r2)) = self.subtitle_state.text_visible_rows.take() {
                write!(writer, "\x1b[0m\x1b[{r1};1H\x1b[2K\x1b[{r2};1H\x1b[2K")?;
                self.playlist.invalidate_cache();
            }
            return Ok(());
        }

        if mode == RenderMode::Kitty {
            if let Some((r1, r2)) = self.subtitle_state.text_visible_rows.take() {
                write!(writer, "\x1b[0m\x1b[{r1};1H\x1b[2K\x1b[{r2};1H\x1b[2K")?;
                self.playlist.invalidate_cache();
            }
            if let Some(seq) = self.subtitle_font.render_subtitle_kitty(
                KITTY_SUBTITLE_ID,
                &lines,
                self.settings.sub_font_size,
                [255, 255, 255],
                avail_w,
                bottom_row,
                self.osd_state.cell_px,
            ) {
                write!(writer, "{seq}")?;
                self.subtitle_state.kitty_visible = true;
            }
        } else {
            if self.subtitle_state.kitty_visible {
                write!(writer, "\x1b_Ga=d,d=I,i={KITTY_SUBTITLE_ID},q=2\x1b\\")?;
                self.subtitle_state.kitty_visible = false;
            }
            if term_h >= 6 {
                let row1 = term_h - 2;
                let row2 = term_h - 1;
                if let Some((old1, old2)) = self.subtitle_state.text_visible_rows {
                    if old1 != row1 || old2 != row2 {
                        write!(writer, "\x1b[0m\x1b[{old1};1H\x1b[2K\x1b[{old2};1H\x1b[2K")?;
                    }
                }
                write!(writer, "\x1b[0m\x1b[{row1};1H\x1b[2K\x1b[{row2};1H\x1b[2K")?;
                self.playlist.invalidate_cache();
                let start_row = if lines.len() == 1 { row2 } else { row1 };
                for (i, line) in lines.iter().take(2).enumerate() {
                    let w = str_width(line);
                    let col = (avail_w as usize).saturating_sub(w) / 2 + 1;
                    let r = start_row + i as u16;
                    write!(writer, "\x1b[{r};{col}H\x1b[1;38;2;255;255;255m{line}\x1b[0m")?;
                }
                self.subtitle_state.text_visible_rows = Some((row1, row2));
            }
        }
        Ok(())
    }
}

/// 暂停状态下尺寸/模式变更时的轻量双线性 RGB 缩放，确保静止帧即时适配新布局且不触发 Seek 跳帧
fn resize_rgb_bilinear(src: &RgbFrame, dst_w: u32, dst_h: u32) -> RgbFrame {
    let dst_w = dst_w.max(1);
    let dst_h = dst_h.max(1);
    if src.width == dst_w && src.height == dst_h {
        return src.clone();
    }
    if src.width == 0 || src.height == 0 || src.data.len() < (src.width * src.height * 3) as usize {
        return RgbFrame {
            width: dst_w,
            height: dst_h,
            data: vec![0; (dst_w * dst_h * 3) as usize],
            pts: src.pts,
        };
    }

    let mut out = vec![0u8; (dst_w * dst_h * 3) as usize];
    let sw = src.width as f32;
    let sh = src.height as f32;
    let dw = dst_w as f32;
    let dh = dst_h as f32;
    let stride = (src.width * 3) as usize;

    for dy in 0..dst_h {
        let sy = ((dy as f32 + 0.5) * sh / dh - 0.5).clamp(0.0, sh - 1.0);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(src.height as usize - 1);
        let fy = sy - y0 as f32;
        let w_y0 = 1.0 - fy;

        for dx in 0..dst_w {
            let sx = ((dx as f32 + 0.5) * sw / dw - 0.5).clamp(0.0, sw - 1.0);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(src.width as usize - 1);
            let fx = sx - x0 as f32;
            let w_x0 = 1.0 - fx;

            let i00 = y0 * stride + x0 * 3;
            let i10 = y0 * stride + x1 * 3;
            let i01 = y1 * stride + x0 * 3;
            let i11 = y1 * stride + x1 * 3;
            let dst_i = ((dy * dst_w + dx) * 3) as usize;

            for c in 0..3 {
                let v00 = src.data[i00 + c] as f32;
                let v10 = src.data[i10 + c] as f32;
                let v01 = src.data[i01 + c] as f32;
                let v11 = src.data[i11 + c] as f32;
                let top = v00 * w_x0 + v10 * fx;
                let bot = v01 * w_x0 + v11 * fx;
                out[dst_i + c] = (top * w_y0 + bot * fy).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    RgbFrame {
        width: dst_w,
        height: dst_h,
        data: out,
        pts: src.pts,
    }
}

/// 按相对步进调整倍速（限制在 0.20x ~ 4.00x，接近 1.00x 自动吸附，避免浮点漂移回不到原速）
fn apply_speed_delta(current: f64, delta: f64) -> f64 {
    let raw = ((current + delta) * 100.0).round() / 100.0;
    let clamped = raw.clamp(0.20, 4.00);
    if (clamped - 1.0).abs() < 0.02 {
        1.0
    } else {
        clamped
    }
}
