// 应用程序核心控制器模块（初始化、协议探测、外层播放列表生命周期与子模块协调）
mod input;
mod playback;
mod render;

use crate::config::{CliLoopMode, Config, RenderMode};
use crate::core::clock::MasterClock;
use crate::error::{Result, VtplayError};
use crate::i18n::{I18n, Lang};
use crate::render::RenderEngine;
use crate::subtitle::SubtitleState;
use crate::tui::{
    AppSettings, HistoryManager, LoopMode, OsdState, PlaylistEntry, PlaylistState, TerminalGuard,
    pixel_osd::PixelFontRenderer,
};
use std::io::{BufWriter, Write, stdout};
use std::path::PathBuf;
use std::time::Instant;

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
    session_loop_mode: LoopMode,
    cached_cell_px: Option<(u32, u32)>,
    command_history: Vec<String>,
    command_history_idx: Option<usize>,
}

impl App {
    #[allow(dead_code)]
    pub fn new(config: Config) -> Self {
        let queue = config
            .files
            .first()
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

        let session_loop_mode = match effective_config.loop_mode {
            Some(CliLoopMode::Stop) => LoopMode::StopAtEnd,
            Some(CliLoopMode::Sequential) => LoopMode::Sequential,
            Some(CliLoopMode::Playlist) => LoopMode::LoopPlaylist,
            Some(CliLoopMode::Single) => LoopMode::LoopSingle,
            None if effective_config.loop_playback => {
                if queue.len() <= 1 {
                    LoopMode::LoopSingle
                } else {
                    LoopMode::LoopPlaylist
                }
            }
            None if effective_config.cli_exit_on_finish => {
                if queue.len() <= 1 {
                    LoopMode::StopAtEnd
                } else {
                    LoopMode::Sequential
                }
            }
            None => settings.loop_mode,
        };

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
            session_loop_mode,
            cached_cell_px: None,
            command_history: Vec::new(),
            command_history_idx: None,
        }
    }

    pub(super) fn i18n(&self) -> I18n {
        I18n(self.lang)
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
            self.config.files.first().map(|f| {
                PlaylistEntry::from_path_or_url(f.to_string_lossy().to_string(), self.config.start)
            })
        }
        .ok_or_else(|| VtplayError::FileNotFound(PathBuf::from("<未指定媒体目标>")))?;

        // 激活终端接管保护（整个多集播放会话期间仅接管一次，切换视频不闪屏）
        let _guard = TerminalGuard::new()?;
        let mut out_writer = BufWriter::with_capacity(8 * 1024 * 1024, stdout());
        self.init_cell_px_cache(&mut out_writer);
        self.probe_render_protocol(&mut out_writer);

        let mut last_result = (0.0, 0.0);

        while self.running {
            self.reset_track_state();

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
            if !self.config.no_history {
                HistoryManager::record(&current_entry.url_or_path, last_pts, duration);
            }
            self.playlist.refresh_caches();

            if let Some(next_entry) = self.pending_switch.take() {
                Self::clear_for_track_switch(&mut out_writer)?;
                current_entry = next_entry;
                continue;
            }

            if reached_eof {
                if let Some(next_entry) = self.next_eof_entry(&current_entry) {
                    Self::clear_for_track_switch(&mut out_writer)?;
                    current_entry = next_entry;
                    continue;
                }
            }

            break;
        }

        Ok(last_result)
    }

    fn probe_render_protocol<W: Write>(&mut self, out_writer: &mut W) {
        // 按需探测启动协议，指定字符模式时不执行任何图形探测，保证秒开
        if self.auto_mode {
            if RenderEngine::supports_kitty() {
                let _ = self.render_engine.probe_kitty_shm(out_writer);
                self.osd_state.kitty_shm = self.render_engine.is_kitty_shm_enabled();
            } else if self.render_engine.probe_sixel(out_writer) {
                self.render_engine.set_mode(RenderMode::Sixel);
                self.osd_state.mode = RenderMode::Sixel;
            }
            return;
        }

        match self.render_engine.current_mode() {
            RenderMode::Kitty => {
                if RenderEngine::supports_kitty() {
                    let _ = self.render_engine.probe_kitty_shm(out_writer);
                    self.osd_state.kitty_shm = self.render_engine.is_kitty_shm_enabled();
                } else if self.render_engine.probe_sixel(out_writer) {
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
            }
            RenderMode::Sixel if !self.render_engine.probe_sixel(out_writer) => {
                self.render_engine.set_mode(RenderMode::HalfBlock);
                self.osd_state.mode = RenderMode::HalfBlock;
                self.osd_state
                    .trigger_notice(self.i18n().tr("notice.fallback_sixel_to_half"));
            }
            _ => {}
        }
    }

    fn reset_track_state(&mut self) {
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
    }

    fn clear_for_track_switch<W: Write>(out_writer: &mut W) -> Result<()> {
        write!(
            out_writer,
            "\x1b_Ga=d,d=A,q=2\x1b\\\x1b_Ga=d,d=a,q=2\x1b\\\x1b[2J\x1b[1;1H"
        )?;
        out_writer.flush()?;
        Ok(())
    }

    fn next_eof_entry(&mut self, current_entry: &PlaylistEntry) -> Option<PlaylistEntry> {
        match self.session_loop_mode {
            LoopMode::StopAtEnd => None,
            LoopMode::Sequential => self.playlist.step_track(1).map(|(_, e)| e),
            LoopMode::LoopPlaylist => self.playlist.step_track(1).map(|(_, e)| e).or_else(|| {
                if self.playlist.queue.is_empty() {
                    None
                } else {
                    self.playlist.playing_idx = Some(0);
                    self.playlist.queue.first().cloned()
                }
            }),
            LoopMode::LoopSingle => {
                let mut replay = current_entry.clone();
                replay.start_pts = None;
                Some(replay)
            }
        }
    }
}
