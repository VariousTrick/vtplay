// 应用播放循环模块（单曲管线驱动、布局同步、暂停态响应、音画同步调度）
use super::App;
use super::render::resize_rgb_bilinear;
use crate::config::RenderMode;
use crate::core::clock::SyncDecision;
use crate::core::pipeline::PlaybackPipeline;
use crate::error::{Result, VtplayError};
use crate::render::{
    Layout,
    buffer::RgbFrame,
    transform::{FitMode, VideoTransform},
};
use crate::tui::PlaylistEntry;
use crossterm::terminal;
use std::io::Write;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

struct LayoutState {
    term_w: u16,
    term_h: u16,
    sidebar_w: u16,
    avail_w: u16,
    diag_rows: u16,
    sub_rows: u16,
    layout: Layout,
    target_w: u32,
    target_h: u32,
    transform: VideoTransform,
    fit_mode: FitMode,
    zoom_level: f64,
}

impl LayoutState {
    fn init(app: &mut App, pipeline: &PlaybackPipeline) -> Result<Self> {
        let (term_w, term_h) = terminal::size()?;
        let sidebar_w = app.playlist.sidebar_width(term_w);
        let avail_w = term_w.saturating_sub(sidebar_w).max(20);
        let diag_rows = app.non_kitty_diag_rows();
        let sub_rows = app.non_kitty_sub_rows(term_h);
        let video_term_h = match app.render_engine.current_mode() {
            RenderMode::Kitty => term_h,
            _ => term_h.saturating_sub(1 + diag_rows + sub_rows).max(1),
        };
        let (mut layout, target_w, target_h) = app.calculate_contain_layout(
            pipeline.source_width(),
            pipeline.source_height(),
            avail_w,
            video_term_h,
        );
        layout.pad_y += diag_rows;
        pipeline.set_target_resolution(target_w, target_h);

        Ok(Self {
            term_w,
            term_h,
            sidebar_w,
            avail_w,
            diag_rows,
            sub_rows,
            layout,
            target_w,
            target_h,
            transform: app.render_engine.transform(),
            fit_mode: app.render_engine.fit_mode(),
            zoom_level: app.render_engine.zoom_pan().zoom,
        })
    }

    fn sync_if_needed<W: Write>(
        &mut self,
        app: &mut App,
        pipeline: &PlaybackPipeline,
        mode_changed: bool,
        out_writer: &mut W,
    ) -> Result<bool> {
        let (cur_term_w, cur_term_h) = terminal::size()?;
        let sidebar_w = app.playlist.sidebar_width(cur_term_w);
        let avail_w = cur_term_w.saturating_sub(sidebar_w).max(20);
        let diag_rows = app.non_kitty_diag_rows();
        let sub_rows = app.non_kitty_sub_rows(cur_term_h);
        let cur_video_h = match app.render_engine.current_mode() {
            RenderMode::Kitty => cur_term_h,
            _ => cur_term_h.saturating_sub(1 + diag_rows + sub_rows).max(1),
        };
        let cur_transform = app.render_engine.transform();
        let cur_fit = app.render_engine.fit_mode();
        let cur_zoom = app.render_engine.zoom_pan().zoom;
        let transform_changed = cur_transform != self.transform;
        let fit_or_zoom_changed =
            cur_fit != self.fit_mode || (cur_zoom - self.zoom_level).abs() > 0.01;
        let geometry_changed = transform_changed
            || fit_or_zoom_changed
            || diag_rows != self.diag_rows
            || sub_rows != self.sub_rows
            || sidebar_w != self.sidebar_w
            || cur_term_w != self.term_w
            || cur_video_h != self.layout.term_h;

        if !mode_changed && !geometry_changed {
            self.term_h = cur_term_h;
            return Ok(false);
        }

        if cur_term_w != self.term_w || cur_term_h != self.term_h {
            app.refresh_cell_px_from_ioctl();
        }

        if geometry_changed {
            write!(
                out_writer,
                "\x1b_Ga=d,d=A,q=2\x1b\\\x1b_Ga=d,d=a,q=2\x1b\\\x1b[2J"
            )?;
            app.osd_state.invalidate_kitty_layers();
            app.subtitle_state.invalidate_cache();
            app.playlist.invalidate_cache();
        }

        self.transform = cur_transform;
        self.fit_mode = cur_fit;
        self.zoom_level = cur_zoom;
        self.diag_rows = diag_rows;
        self.sub_rows = sub_rows;
        self.term_w = cur_term_w;
        self.term_h = cur_term_h;
        self.sidebar_w = sidebar_w;
        self.avail_w = avail_w;

        let (mut new_layout, new_target_w, new_target_h) = app.calculate_contain_layout(
            pipeline.source_width(),
            pipeline.source_height(),
            avail_w,
            cur_video_h,
        );
        new_layout.pad_y += diag_rows;
        self.layout = new_layout;
        self.target_w = new_target_w;
        self.target_h = new_target_h;
        pipeline.set_target_resolution(new_target_w, new_target_h);
        Ok(true)
    }
}

impl App {
    pub(super) fn play_single_entry<W: Write>(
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

        self.prepare_subtitles_for_entry(&file_path, is_network_url);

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

        let mut layout_state = LayoutState::init(self, &pipeline)?;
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
        let start_base = start_opt.unwrap_or(0.0);
        let end_limit = self.config.end.map(|e| e.max(0.0));
        let dur_limit = self.config.duration.map(|d| start_base + d.max(0.0));
        let stop_at_pts = match (end_limit, dur_limit) {
            (Some(e), Some(d)) => Some(e.min(d)),
            (a, b) => a.or(b),
        };

        while self.running && self.pending_switch.is_none() {
            // 1. 处理用户键盘事件
            let mode_changed = self.handle_input_events(&pipeline, path_str, out_writer)?;
            if !self.running || self.pending_switch.is_some() {
                break;
            }

            // 2. 暂停状态响应（停止帧提取与时钟步进，但持续响应键盘、列表与 OSD 状态更新）
            if self.osd_state.paused {
                self.handle_paused_tick(
                    &pipeline,
                    path_str,
                    mode_changed,
                    &mut layout_state,
                    &mut last_raw_frame,
                    &mut last_paused_osd_draw,
                    out_writer,
                )?;
                thread::sleep(Duration::from_millis(25));
                continue;
            }

            // 3. 终端窗口尺寸变更、分屏开关或模式切换响应
            layout_state.sync_if_needed(self, &pipeline, mode_changed, out_writer)?;

            // 4. 从后台有界队列提取预解码成品帧（超时 15ms，绝不阻塞 UI）
            let Some((frame_gen, mut frame)) =
                pipeline.pop_video_frame_timeout(Duration::from_millis(15))
            else {
                let is_seeking = self
                    .last_seek_at
                    .is_some_and(|t| t.elapsed() < Duration::from_millis(600));
                if !is_seeking && pipeline.is_eof() {
                    reached_eof = true;
                    break;
                }
                continue;
            };

            if frame_gen < self.current_seek_gen {
                continue;
            }
            if layout_state.target_w > 0
                && layout_state.target_h > 0
                && (frame.width != layout_state.target_w || frame.height != layout_state.target_h)
            {
                continue;
            }

            // Seek 后到达的首帧瞬态直刷（零等待、零丢帧、即刻呈现并对齐系统主时钟）
            if self.pending_seek_snap {
                self.pending_seek_snap = false;
                self.clock.seek_to(frame.pts);
                self.osd_state.current_secs = frame.pts;
                self.clock.record_rendered_frame();
                let frame_pts = frame.pts;
                self.render_frame_and_hud(
                    &mut frame,
                    frame_pts,
                    path_str,
                    &pipeline,
                    &layout_state,
                    &mut last_raw_frame,
                    out_writer,
                )?;
                continue;
            }

            // 5. 帧调度：优先以硬件音频时钟为基准，无音频时回退至 CPU 绝对单调时钟
            let audio_pts = pipeline.current_audio_pts();
            match self.schedule_frame_pts(frame.pts, audio_pts) {
                SyncDecision::Drop => {
                    self.clock.evaluate_frame(frame.pts);
                    continue;
                }
                SyncDecision::Wait(dur) => {
                    self.wait_for_frame_pts(
                        dur,
                        &pipeline,
                        path_str,
                        &mut layout_state,
                        out_writer,
                    )?;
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

            let current_pts = audio_pts.unwrap_or(frame.pts);
            final_pts = current_pts;
            if stop_at_pts.is_some_and(|limit| current_pts >= limit) {
                self.running = false;
                break;
            }
            self.check_ab_loop_jump(current_pts, &pipeline);

            self.render_frame_and_hud(
                &mut frame,
                current_pts,
                path_str,
                &pipeline,
                &layout_state,
                &mut last_raw_frame,
                out_writer,
            )?;
        }

        if reached_eof && self.running && self.pending_switch.is_none() && !self.osd_state.paused {
            self.drain_eof_audio(&pipeline);
        }

        Ok((final_pts, duration, reached_eof))
    }

    fn prepare_subtitles_for_entry(&mut self, file_path: &PathBuf, is_network_url: bool) {
        self.pending_sub_drop = None;
        self.osd_state.sub_confirm_prompt = None;
        self.osd_state.sub_path_input = None;

        if !is_network_url {
            if let Some(err) = self.subtitle_state.load_for_video(
                file_path,
                self.config.sub_file.as_deref(),
                self.settings.sub_enabled,
            ) {
                self.osd_state
                    .trigger_notice(err.format_message(self.i18n()));
            }
            return;
        }

        if let Some(ref sub) = self.config.sub_file {
            if let Some(err) =
                self.subtitle_state
                    .load_for_video(file_path, Some(sub.as_path()), true)
            {
                self.osd_state
                    .trigger_notice(err.format_message(self.i18n()));
            }
        } else {
            self.subtitle_state.cues.clear();
            self.subtitle_state.tracks.clear();
            self.subtitle_state.matched_count = 0;
            self.subtitle_state.active_track = None;
            self.subtitle_state.invalidate_cache();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_paused_tick<W: Write>(
        &mut self,
        pipeline: &PlaybackPipeline,
        path_str: &str,
        mode_changed: bool,
        layout_state: &mut LayoutState,
        last_raw_frame: &mut Option<RgbFrame>,
        last_paused_osd_draw: &mut Instant,
        out_writer: &mut W,
    ) -> Result<()> {
        let layout_changed =
            layout_state.sync_if_needed(self, pipeline, mode_changed, out_writer)?;
        if layout_changed {
            self.needs_paused_redraw = true;
        }
        let paused_dirty = layout_changed
            || self.needs_paused_redraw
            || self.osd_state.active_popup.is_some();

        if self.pending_seek_snap {
            if let Some((frame_gen, mut frame)) =
                pipeline.pop_video_frame_timeout(Duration::from_millis(50))
            {
                if frame_gen >= self.current_seek_gen {
                    self.pending_seek_snap = false;
                    self.needs_paused_redraw = false;
                    self.clock.seek_to(frame.pts);
                    self.osd_state.current_secs = frame.pts;
                    Self::save_raw_frame(last_raw_frame, &frame);
                    self.render_engine
                        .render_frame(&mut frame, &layout_state.layout, out_writer)?;
                }
            }
        } else if self.needs_paused_redraw {
            self.needs_paused_redraw = false;
            if let Some(ref raw) = *last_raw_frame {
                let mut frame_copy =
                    if raw.width != layout_state.target_w || raw.height != layout_state.target_h {
                        resize_rgb_bilinear(raw, layout_state.target_w, layout_state.target_h)
                    } else {
                        raw.clone()
                    };
                self.render_engine.render_frame(
                    &mut frame_copy,
                    &layout_state.layout,
                    out_writer,
                )?;
            }
        }

        if paused_dirty || last_paused_osd_draw.elapsed() >= Duration::from_millis(150) {
            *last_paused_osd_draw = Instant::now();
            let current_pts = pipeline
                .current_audio_pts()
                .unwrap_or_else(|| self.clock.current_time());
            self.render_hud(
                layout_state.term_w,
                layout_state.term_h,
                layout_state.avail_w,
                current_pts,
                path_str,
                pipeline,
                out_writer,
            )?;
            out_writer.flush()?;
        }
        Ok(())
    }

    fn wait_for_frame_pts<W: Write>(
        &mut self,
        dur: Duration,
        pipeline: &PlaybackPipeline,
        path_str: &str,
        layout_state: &mut LayoutState,
        out_writer: &mut W,
    ) -> Result<()> {
        // 对齐 MPV：按实际音画差值等待（上限 500ms），并以 10ms 为切片持续响应按键，绝不阻塞 Seek/暂停
        let deadline = Instant::now() + dur.min(Duration::from_millis(500));
        while Instant::now() < deadline {
            let inner_mode_changed = self.handle_input_events(pipeline, path_str, out_writer)?;
            if inner_mode_changed {
                layout_state.sync_if_needed(self, pipeline, true, out_writer)?;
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
                thread::sleep((rem - Duration::from_millis(2)).min(Duration::from_millis(10)));
            } else if rem > Duration::from_micros(500) {
                thread::yield_now();
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn render_frame_and_hud<W: Write>(
        &mut self,
        frame: &mut RgbFrame,
        pts_secs: f64,
        path_str: &str,
        pipeline: &PlaybackPipeline,
        layout_state: &LayoutState,
        last_raw_frame: &mut Option<RgbFrame>,
        out_writer: &mut W,
    ) -> Result<()> {
        Self::save_raw_frame(last_raw_frame, frame);
        self.render_engine
            .render_frame(frame, &layout_state.layout, out_writer)?;
        self.render_hud(
            layout_state.term_w,
            layout_state.term_h,
            layout_state.avail_w,
            pts_secs,
            path_str,
            pipeline,
            out_writer,
        )?;
        out_writer.flush()?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn render_hud<W: Write>(
        &mut self,
        term_w: u16,
        term_h: u16,
        avail_w: u16,
        pts_secs: f64,
        path_str: &str,
        pipeline: &PlaybackPipeline,
        out_writer: &mut W,
    ) -> Result<()> {
        self.render_osd(avail_w, term_h, pts_secs, pipeline, out_writer)?;
        if let Some(sb) =
            self.playlist
                .render_if_needed(term_w, term_h, path_str, &self.settings)
        {
            out_writer.write_all(sb.as_bytes())?;
        }
        self.render_active_overlays(avail_w, term_h, out_writer)?;
        Ok(())
    }

    fn check_ab_loop_jump(&mut self, current_pts: f64, pipeline: &PlaybackPipeline) {
        let Some((a, b)) = self.ab_loop_a.zip(self.ab_loop_b) else {
            return;
        };
        let cooldown_ok = self
            .last_ab_jump_at
            .is_none_or(|t| t.elapsed() >= Duration::from_millis(250));
        if current_pts >= b && cooldown_ok {
            self.last_ab_jump_at = Some(Instant::now());
            self.last_seek_at = Some(Instant::now());
            self.current_seek_gen += 1;
            self.pending_seek_snap = true;
            self.clock.seek_to(a);
            pipeline.seek(a, self.current_seek_gen, current_pts);
        }
    }

    fn drain_eof_audio(&mut self, pipeline: &PlaybackPipeline) {
        // 自然播到片尾时，等待音频输出缓冲区剩余尾音播完（上限 2 秒，同时响应按键退出）
        let drain_deadline = Instant::now() + Duration::from_secs(2);
        while pipeline.audio_buffered_secs() > 0.02 && Instant::now() < drain_deadline {
            if crossterm::event::poll(Duration::from_millis(20)).unwrap_or(false) {
                if let Ok(crossterm::event::Event::Key(key)) = crossterm::event::read() {
                    if matches!(
                        key.code,
                        crossterm::event::KeyCode::Char('q') | crossterm::event::KeyCode::Char('Q')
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

    /// 帧调度决策（音频主时钟优先，无音频时使用单调 CPU 壁钟）
    fn schedule_frame_pts(&mut self, frame_pts: f64, audio_pts: Option<f64>) -> SyncDecision {
        if let Some(a_pts) = audio_pts {
            let diff = frame_pts - a_pts;
            // 音画相差超过 3 秒时回退到 CPU 单调时钟按正常倍速稳步调度
            if diff.abs() > 3.0 {
                return self.clock.evaluate_frame(frame_pts);
            }
            if diff < -0.050 {
                return SyncDecision::Drop;
            }
            if diff > 0.003 {
                let wall_wait = diff / self.speed.max(0.25);
                return SyncDecision::Wait(
                    Duration::from_secs_f64(wall_wait).min(Duration::from_millis(500)),
                );
            }
            SyncDecision::Render
        } else {
            self.clock.evaluate_frame(frame_pts)
        }
    }
}
