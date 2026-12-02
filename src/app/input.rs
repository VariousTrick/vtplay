// 应用输入处理与动作分发模块（弹窗键盘拦截、拖拽导入、快捷键动作响应）
use super::App;
use crate::config::{HwdecMode, RenderMode};
use crate::core::pipeline::PlaybackPipeline;
use crate::error::Result;
use crate::render::transform::{FitMode, VideoTransform};
use crate::tui::event::{complete_command_prefix, parse_action};
use crate::tui::{
    FavoritesManager, LoopMode, PlayerAction, PlaylistEntry, PlaylistTab, drain_actions,
    drain_raw_inputs, drain_raw_keys, parse_single_path_input, parse_time_input,
};
use crossterm::event::KeyCode;
use crossterm::terminal;
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

impl App {
    /// 排空键盘事件并响应播放控制；返回 Ok(true) 表示渲染模式发生变化
    pub(super) fn handle_input_events<W: Write>(
        &mut self,
        pipeline: &PlaybackPipeline,
        current_url: &str,
        writer: &mut W,
    ) -> Result<bool> {
        if self.osd_state.show_help {
            self.handle_help_keys(writer)?;
            return Ok(false);
        }
        if self.subtitle_state.show_menu {
            self.handle_sub_menu_keys(writer)?;
            return Ok(false);
        }
        if self.osd_state.show_lut_menu {
            self.handle_lut_menu_keys(writer)?;
            return Ok(false);
        }
        if self.osd_state.command_input.is_some() {
            return self.handle_command_input(pipeline, current_url, writer);
        }
        if self.osd_state.zoom_mode {
            self.handle_zoom_mode_keys()?;
            return Ok(false);
        }
        if self.osd_state.goto_input.is_some() {
            self.handle_goto_input(pipeline)?;
            return Ok(false);
        }
        if self.pending_sub_drop.is_some() {
            self.handle_pending_sub_drop()?;
            return Ok(false);
        }
        if self.osd_state.sub_path_input.is_some() {
            self.handle_sub_path_input()?;
            return Ok(false);
        }

        let (actions, dropped) = drain_actions(Duration::from_millis(1), &self.settings.keymap)?;
        self.handle_dropped_files(dropped);

        let mut mode_changed = false;
        for action in actions {
            if self.dispatch_player_action(
                action,
                pipeline,
                current_url,
                writer,
                &mut mode_changed,
            )? {
                return Ok(false);
            }
        }
        Ok(mode_changed)
    }

    fn clear_kitty_and_screen<W: Write>(
        &mut self,
        invalidate_sub_and_playlist: bool,
        writer: &mut W,
    ) -> Result<()> {
        self.needs_paused_redraw = true;
        self.osd_state.invalidate_kitty_layers();
        if invalidate_sub_and_playlist {
            self.subtitle_state.invalidate_cache();
            self.playlist.invalidate_cache();
        }
        write!(
            writer,
            "\x1b_Ga=d,d=A,q=2\x1b\\\x1b_Ga=d,d=a,q=2\x1b\\\x1b[2J"
        )?;
        writer.flush()?;
        Ok(())
    }

    fn handle_help_keys<W: Write>(&mut self, writer: &mut W) -> Result<()> {
        let keys = drain_raw_keys(Duration::from_millis(1))?;
        let total = self.settings.keymap.help_rows(self.lang).len();
        let (_, term_h) = terminal::size().unwrap_or((120, 40));
        let max_rows = (term_h as usize).saturating_sub(7).max(4);
        let max_scroll = total.saturating_sub(max_rows);
        for key in keys {
            match key.code {
                KeyCode::Esc | KeyCode::Char('?') | KeyCode::F(1) | KeyCode::Char('q') => {
                    self.osd_state.show_help = false;
                    self.clear_kitty_and_screen(false, writer)?;
                    break;
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    self.osd_state.help_scroll = self.osd_state.help_scroll.saturating_sub(1);
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.osd_state.help_scroll = (self.osd_state.help_scroll + 1).min(max_scroll);
                }
                KeyCode::PageUp => {
                    self.osd_state.help_scroll = self.osd_state.help_scroll.saturating_sub(6);
                }
                KeyCode::PageDown => {
                    self.osd_state.help_scroll = (self.osd_state.help_scroll + 6).min(max_scroll);
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn handle_sub_menu_keys<W: Write>(&mut self, writer: &mut W) -> Result<()> {
        let keys = drain_raw_keys(Duration::from_millis(1))?;
        let total = self.subtitle_state.menu_items(self.i18n()).len();
        for key in keys {
            match key.code {
                KeyCode::Esc | KeyCode::Char('S') => {
                    self.subtitle_state.show_menu = false;
                    self.clear_kitty_and_screen(true, writer)?;
                    break;
                }
                KeyCode::Up | KeyCode::Char('k') if total > 0 => {
                    self.subtitle_state.menu_cursor = if self.subtitle_state.menu_cursor == 0 {
                        total - 1
                    } else {
                        self.subtitle_state.menu_cursor - 1
                    };
                }
                KeyCode::Down | KeyCode::Char('j') if total > 0 => {
                    self.subtitle_state.menu_cursor = (self.subtitle_state.menu_cursor + 1) % total;
                }
                KeyCode::Enter => {
                    let idx = self.subtitle_state.menu_cursor;
                    self.subtitle_state.show_menu = false;
                    self.clear_kitty_and_screen(true, writer)?;
                    if idx == 0 {
                        self.subtitle_state.disable_track();
                        self.osd_state
                            .trigger_notice(self.i18n().sub_disabled_notice());
                    } else if idx == 1 {
                        self.osd_state.sub_path_input = Some(String::new());
                    } else {
                        match self.subtitle_state.select_track(idx - 2) {
                            Ok(count) => {
                                let name = self
                                    .subtitle_state
                                    .active_track_name()
                                    .unwrap_or_default();
                                self.osd_state
                                    .trigger_notice(self.i18n().sub_loaded_notice(&name, count));
                            }
                            Err(err) => {
                                log::warn!("加载外挂字幕失败: {:?}", err);
                                self.osd_state
                                    .trigger_notice(err.format_message(self.i18n()));
                            }
                        }
                    }
                    break;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn handle_lut_menu_keys<W: Write>(&mut self, writer: &mut W) -> Result<()> {
        let keys = drain_raw_keys(Duration::from_millis(1))?;
        let (items, _) = self.render_engine.lut_list_items();
        let total = items.len();
        for key in keys {
            match key.code {
                KeyCode::Esc | KeyCode::Char('C') => {
                    self.osd_state.show_lut_menu = false;
                    self.clear_kitty_and_screen(false, writer)?;
                    break;
                }
                KeyCode::Up | KeyCode::Char('k') if total > 0 => {
                    self.osd_state.lut_cursor = if self.osd_state.lut_cursor == 0 {
                        total - 1
                    } else {
                        self.osd_state.lut_cursor - 1
                    };
                }
                KeyCode::Down | KeyCode::Char('j') if total > 0 => {
                    self.osd_state.lut_cursor = (self.osd_state.lut_cursor + 1) % total;
                }
                KeyCode::Enter => {
                    let idx = self.osd_state.lut_cursor;
                    self.osd_state.show_lut_menu = false;
                    self.clear_kitty_and_screen(false, writer)?;
                    match self.render_engine.select_filter_index(idx) {
                        Ok((label, hue, is_original)) => {
                            self.needs_paused_redraw = true;
                            self.osd_state.filter_label =
                                if is_original { None } else { Some(label.clone()) };
                            self.osd_state.trigger_filter(label, hue);
                        }
                        Err(err) => {
                            log::warn!("加载外部 .cube LUT 失败: {}", err);
                            self.osd_state
                                .trigger_notice(self.i18n().notice_lut_failed());
                        }
                    }
                    break;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn handle_command_input<W: Write>(
        &mut self,
        pipeline: &PlaybackPipeline,
        current_url: &str,
        writer: &mut W,
    ) -> Result<bool> {
        let (keys, pastes) = drain_raw_inputs(Duration::from_millis(1))?;
        for pasted in pastes {
            if let Some(buf) = &mut self.osd_state.command_input {
                let clean = pasted.trim();
                if !clean.is_empty() && buf.len() + clean.len() <= 512 {
                    buf.push_str(clean);
                }
            }
        }
        let mut mode_changed = false;
        for key in keys {
            match key.code {
                KeyCode::Esc => {
                    self.osd_state.command_input = None;
                    self.command_history_idx = None;
                    self.needs_paused_redraw = true;
                    break;
                }
                KeyCode::Tab => {
                    if let Some(buf) = &mut self.osd_state.command_input {
                        if !buf.contains(' ') {
                            if let Some(full) = complete_command_prefix(buf) {
                                *buf = format!("{full} ");
                            }
                        }
                    }
                }
                KeyCode::Up => {
                    if !self.command_history.is_empty() {
                        let next_idx = match self.command_history_idx {
                            None => self.command_history.len() - 1,
                            Some(i) => i.saturating_sub(1),
                        };
                        self.command_history_idx = Some(next_idx);
                        self.osd_state.command_input =
                            Some(self.command_history[next_idx].clone());
                    }
                }
                KeyCode::Down => {
                    if let Some(idx) = self.command_history_idx {
                        if idx + 1 < self.command_history.len() {
                            let next_idx = idx + 1;
                            self.command_history_idx = Some(next_idx);
                            self.osd_state.command_input =
                                Some(self.command_history[next_idx].clone());
                        } else {
                            self.command_history_idx = None;
                            self.osd_state.command_input = Some(String::new());
                        }
                    }
                }
                KeyCode::Enter => {
                    self.command_history_idx = None;
                    if let Some(raw) = self.osd_state.command_input.take() {
                        let cmd = raw.trim().to_string();
                        self.needs_paused_redraw = true;
                        if !cmd.is_empty() {
                            if self.command_history.last().map(String::as_str) != Some(cmd.as_str())
                            {
                                self.command_history.push(cmd.clone());
                                if self.command_history.len() > 50 {
                                    self.command_history.remove(0);
                                }
                            }
                            self.execute_command(
                                &cmd,
                                pipeline,
                                current_url,
                                writer,
                                &mut mode_changed,
                            )?;
                        }
                    }
                    break;
                }
                KeyCode::Backspace => {
                    self.command_history_idx = None;
                    if let Some(buf) = &mut self.osd_state.command_input {
                        buf.pop();
                    }
                }
                KeyCode::Char(c) if !c.is_control() => {
                    self.command_history_idx = None;
                    if let Some(buf) = &mut self.osd_state.command_input {
                        if buf.len() < 512 {
                            buf.push(c);
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(mode_changed)
    }

    fn execute_command<W: Write>(
        &mut self,
        cmd: &str,
        pipeline: &PlaybackPipeline,
        current_url: &str,
        writer: &mut W,
        mode_changed: &mut bool,
    ) -> Result<()> {
        let mut parts = cmd.splitn(2, char::is_whitespace);
        let name = parts.next().unwrap_or("").trim().to_ascii_lowercase();
        let arg = parts.next().map(str::trim).filter(|s| !s.is_empty());

        match name.as_str() {
            "goto" | "seek-to" => {
                let Some(ts) = arg.and_then(parse_time_input) else {
                    self.osd_state
                        .trigger_notice(self.i18n().notice_invalid_time());
                    return Ok(());
                };
                let max_target = (pipeline.duration() - 0.5).max(0.0);
                let target = ts.clamp(0.0, max_target);
                self.last_seek_at = Some(Instant::now());
                self.current_seek_gen += 1;
                self.pending_seek_snap = true;
                self.clock.seek_to(target);
                let _ = pipeline.seek(target, self.current_seek_gen, target);
                self.osd_state.current_secs = target;
                self.osd_state.trigger_seek(0);
                return Ok(());
            }
            "mode" => {
                let Some(m) = arg.and_then(|s| match s.to_ascii_lowercase().as_str() {
                    "kitty" => Some(RenderMode::Kitty),
                    "sixel" => Some(RenderMode::Sixel),
                    "sextant" => Some(RenderMode::Sextant),
                    "half-block" | "halfblock" => Some(RenderMode::HalfBlock),
                    "braille" => Some(RenderMode::Braille),
                    "ascii" => Some(RenderMode::Ascii),
                    _ => None,
                }) else {
                    self.osd_state
                        .trigger_notice(self.i18n().tr_fmt("notice.unknown_command", &[("cmd", cmd)]));
                    return Ok(());
                };
                self.render_engine.set_mode(m);
                self.osd_state.kitty_shm = self.render_engine.is_kitty_shm_enabled();
                self.osd_state.mode = m;
                *mode_changed = true;
                self.needs_paused_redraw = true;
                self.osd_state.trigger_mode(m);
                self.clear_kitty_and_screen(true, writer)?;
                return Ok(());
            }
            "hwdec" => {
                let Some(next_mode) = arg.and_then(HwdecMode::from_str) else {
                    self.osd_state
                        .trigger_notice(self.i18n().tr_fmt("notice.unknown_command", &[("cmd", cmd)]));
                    return Ok(());
                };
                let cur_pts = pipeline
                    .current_audio_pts()
                    .unwrap_or_else(|| self.clock.current_time());
                self.current_seek_gen += 1;
                self.pending_seek_snap = true;
                self.config.hwdec = Some(next_mode);
                self.config.no_hwaccel = next_mode == HwdecMode::No;
                pipeline.switch_hwdec(next_mode, cur_pts, self.current_seek_gen);
                let label = next_mode.display_name(self.lang);
                self.osd_state.trigger_notice(format!("[H/W] {label}"));
                return Ok(());
            }
            "sub" => {
                if let Some(a) = arg {
                    if a.eq_ignore_ascii_case("off") || a.eq_ignore_ascii_case("none") {
                        self.subtitle_state.disable_track();
                        self.needs_paused_redraw = true;
                        self.osd_state
                            .trigger_notice(self.i18n().sub_disabled_notice());
                    } else if let Some(path) = parse_single_path_input(a) {
                        self.load_external_subtitle(&path);
                    } else {
                        self.osd_state
                            .trigger_notice(self.i18n().sub_enter_valid_path());
                    }
                    return Ok(());
                }
            }
            "lut" => {
                if let Some(a) = arg {
                    let q = a.to_ascii_lowercase();
                    let (items, _) = self.render_engine.lut_list_items();
                    let idx_opt = if q == "off" || q == "none" || q == "original" {
                        Some(0)
                    } else {
                        items.iter().position(|it| it.to_ascii_lowercase().contains(&q))
                    };
                    if let Some(idx) = idx_opt {
                        match self.render_engine.select_filter_index(idx) {
                            Ok((label, hue, is_original)) => {
                                self.needs_paused_redraw = true;
                                self.osd_state.filter_label =
                                    if is_original { None } else { Some(label.clone()) };
                                self.osd_state.trigger_filter(label, hue);
                            }
                            Err(_) => {
                                self.osd_state
                                    .trigger_notice(self.i18n().notice_lut_failed());
                            }
                        }
                    } else {
                        self.osd_state
                            .trigger_notice(self.i18n().tr_fmt("notice.lut_not_found", &[("name", a)]));
                    }
                    return Ok(());
                }
            }
            "fit" => {
                let Some(mode) = arg.and_then(FitMode::from_str) else {
                    self.osd_state
                        .trigger_notice(self.i18n().tr_fmt("notice.unknown_command", &[("cmd", cmd)]));
                    return Ok(());
                };
                self.render_engine.set_fit_mode(mode);
                self.needs_paused_redraw = true;
                let lbl = mode.label(self.lang);
                self.osd_state
                    .trigger_notice(self.i18n().tr_fmt("notice.fit_mode", &[("mode", lbl)]));
                return Ok(());
            }
            "zoom" => {
                match arg {
                    None => {
                        self.osd_state.zoom_mode = !self.osd_state.zoom_mode;
                        self.osd_state.zoom_level = self.render_engine.zoom_pan().zoom;
                        self.needs_paused_redraw = true;
                    }
                    Some(a) if a.eq_ignore_ascii_case("reset") || a.eq_ignore_ascii_case("off") => {
                        self.render_engine.zoom_pan_mut().reset();
                        self.osd_state.zoom_mode = false;
                        self.osd_state.zoom_level = 1.0;
                        self.needs_paused_redraw = true;
                        self.osd_state
                            .trigger_notice(self.i18n().tr("notice.zoom_reset"));
                    }
                    Some(a) => {
                        if let Ok(z) = a.parse::<f64>() {
                            let clamped = z.clamp(1.0, 4.0);
                            self.render_engine.zoom_pan_mut().zoom = clamped;
                            if (clamped - 1.0).abs() < 0.01 {
                                self.render_engine.zoom_pan_mut().reset();
                            }
                            self.osd_state.zoom_level = self.render_engine.zoom_pan().zoom;
                            self.needs_paused_redraw = true;
                            self.osd_state.trigger_notice(format!(
                                "[ZOOM] {:.2}x",
                                self.osd_state.zoom_level
                            ));
                        } else {
                            self.osd_state.trigger_notice(
                                self.i18n().tr_fmt("notice.unknown_command", &[("cmd", cmd)]),
                            );
                        }
                    }
                }
                return Ok(());
            }
            _ => {}
        }

        if let Some(action) = parse_action(cmd) {
            let _ =
                self.dispatch_player_action(action, pipeline, current_url, writer, mode_changed)?;
        } else {
            self.osd_state
                .trigger_notice(self.i18n().tr_fmt("notice.unknown_command", &[("cmd", cmd)]));
        }
        Ok(())
    }

    fn handle_zoom_mode_keys(&mut self) -> Result<()> {
        let keys = drain_raw_keys(Duration::from_millis(1))?;
        for key in keys {
            match key.code {
                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('w') => {
                    self.osd_state.zoom_mode = false;
                    self.needs_paused_redraw = true;
                    break;
                }
                KeyCode::Char('+') | KeyCode::Char('=') | KeyCode::Char(']') => {
                    self.render_engine.zoom_pan_mut().adjust_zoom(0.25);
                    self.osd_state.zoom_level = self.render_engine.zoom_pan().zoom;
                    self.needs_paused_redraw = true;
                }
                KeyCode::Char('-') | KeyCode::Char('_') | KeyCode::Char('[') => {
                    self.render_engine.zoom_pan_mut().adjust_zoom(-0.25);
                    self.osd_state.zoom_level = self.render_engine.zoom_pan().zoom;
                    self.needs_paused_redraw = true;
                }
                KeyCode::Char('0') | KeyCode::Char('r') => {
                    self.render_engine.zoom_pan_mut().reset();
                    self.osd_state.zoom_level = 1.0;
                    self.needs_paused_redraw = true;
                }
                KeyCode::Left | KeyCode::Char('h') => {
                    self.render_engine.zoom_pan_mut().pan_by(-0.15, 0.0);
                    self.needs_paused_redraw = true;
                }
                KeyCode::Right | KeyCode::Char('l') => {
                    self.render_engine.zoom_pan_mut().pan_by(0.15, 0.0);
                    self.needs_paused_redraw = true;
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    self.render_engine.zoom_pan_mut().pan_by(0.0, -0.15);
                    self.needs_paused_redraw = true;
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.render_engine.zoom_pan_mut().pan_by(0.0, 0.15);
                    self.needs_paused_redraw = true;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn handle_goto_input(&mut self, pipeline: &PlaybackPipeline) -> Result<()> {
        let keys = drain_raw_keys(Duration::from_millis(1))?;
        for key in keys {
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
        Ok(())
    }

    fn handle_pending_sub_drop(&mut self) -> Result<()> {
        let keys = drain_raw_keys(Duration::from_millis(1))?;
        for key in keys {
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
                    self.osd_state
                        .trigger_notice(self.i18n().sub_drop_cancelled());
                    break;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn handle_sub_path_input(&mut self) -> Result<()> {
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
                            self.osd_state
                                .trigger_notice(self.i18n().sub_enter_valid_path());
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
        Ok(())
    }

    fn handle_dropped_files(&mut self, dropped: crate::tui::event::DroppedItems) {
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
                self.osd_state
                    .trigger_notice(self.i18n().notice_drop_many());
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
    }

    /// 分发单条玩家动作；返回 Ok(true) 表示需要立即中断本帧输入处理（退出或切流）
    fn dispatch_player_action<W: Write>(
        &mut self,
        action: PlayerAction,
        pipeline: &PlaybackPipeline,
        current_url: &str,
        writer: &mut W,
        mode_changed: &mut bool,
    ) -> Result<bool> {
        match action {
            PlayerAction::Quit => {
                self.running = false;
                return Ok(true);
            }
            PlayerAction::BackOrClose => {
                self.handle_back_or_close(writer)?;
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
            PlayerAction::PlaylistUp if self.playlist.visible => self.playlist.move_cursor(-1),
            PlayerAction::PlaylistDown if self.playlist.visible => self.playlist.move_cursor(1),
            PlayerAction::PlaylistTabPrev if self.playlist.visible => {
                self.playlist.cycle_tab(false)
            }
            PlayerAction::PlaylistTabNext if self.playlist.visible => self.playlist.cycle_tab(true),
            PlayerAction::PlaylistTabSelect(idx) if self.playlist.visible => {
                self.playlist.switch_tab(PlaylistTab::from_index(idx));
            }
            PlayerAction::PlaylistPlaySelected if self.playlist.visible => {
                if let Some((_, entry)) = self.playlist.activate_selected() {
                    self.pending_switch = Some(entry);
                    return Ok(true);
                }
            }
            PlayerAction::PlaylistRemoveSelected if self.playlist.visible => {
                self.playlist.remove_selected();
            }
            PlayerAction::PlaylistUp
            | PlayerAction::PlaylistDown
            | PlayerAction::PlaylistTabPrev
            | PlayerAction::PlaylistTabNext
            | PlayerAction::PlaylistTabSelect(_)
            | PlayerAction::PlaylistPlaySelected
            | PlayerAction::PlaylistRemoveSelected => {}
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
                self.session_loop_mode = self.session_loop_mode.next();
                if !self.config.cli_exit_on_finish {
                    self.settings.loop_mode = self.session_loop_mode;
                    self.settings.auto_next = self.settings.loop_mode != LoopMode::StopAtEnd;
                    let _ = self.settings.save();
                }
                let msg = match self.session_loop_mode {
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
                    return Ok(true);
                }
                self.osd_state
                    .trigger_notice(self.i18n().tr("notice.last_track"));
            }
            PlayerAction::PrevTrack => {
                if let Some((_, entry)) = self.playlist.step_track(-1) {
                    self.pending_switch = Some(entry);
                    return Ok(true);
                }
                self.osd_state
                    .trigger_notice(self.i18n().tr("notice.first_track"));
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
            PlayerAction::ToggleHwdec => self.handle_toggle_hwdec(pipeline),
            PlayerAction::CycleRenderMode => {
                let new_mode = self.render_engine.cycle_mode(writer);
                self.osd_state.kitty_shm = self.render_engine.is_kitty_shm_enabled();
                self.osd_state.mode = new_mode;
                *mode_changed = true;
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
                self.osd_state.filter_label = if is_original { None } else { Some(label.clone()) };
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
                    self.clear_kitty_and_screen(true, writer)?;
                }
            }
            PlayerAction::ToggleSubtitles => self.handle_toggle_subtitles(),
            PlayerAction::ToggleSubMenu => {
                self.subtitle_state.show_menu = !self.subtitle_state.show_menu;
                if self.osd_state.show_help {
            self.handle_help_keys(writer)?;
            return Ok(false);
        }
        if self.subtitle_state.show_menu {
                    self.osd_state.show_help = false;
                    self.osd_state.show_lut_menu = false;
                    self.subtitle_state.menu_cursor = if self.subtitle_state.is_active() {
                        self.subtitle_state.active_track.map_or(0, |i| i + 2)
                    } else {
                        0
                    };
                } else {
                    self.clear_kitty_and_screen(true, writer)?;
                }
            }
            PlayerAction::SubDelay(delta) => self.apply_sub_delay_delta(delta),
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
                self.update_transform_label(tf);
                self.osd_state
                    .trigger_notice(self.i18n().notice_rotation(&tf.label(self.lang)));
            }
            PlayerAction::ToggleFlipH => {
                let tf = self.render_engine.toggle_flip_h();
                self.update_transform_label(tf);
                let msg = self
                    .i18n()
                    .tr_fmt("notice.flip_h", &[("label", &tf.label(self.lang))]);
                self.osd_state.trigger_notice(msg);
            }
            PlayerAction::ToggleFlipV => {
                let tf = self.render_engine.toggle_flip_v();
                self.update_transform_label(tf);
                let msg = self
                    .i18n()
                    .tr_fmt("notice.flip_v", &[("label", &tf.label(self.lang))]);
                self.osd_state.trigger_notice(msg);
            }
            PlayerAction::CycleFitMode => {
                let mode = self.render_engine.cycle_fit_mode();
                self.needs_paused_redraw = true;
                let lbl = mode.label(self.lang);
                self.osd_state
                    .trigger_notice(self.i18n().tr_fmt("notice.fit_mode", &[("mode", lbl)]));
            }
            PlayerAction::ToggleZoomMode => {
                self.osd_state.zoom_mode = !self.osd_state.zoom_mode;
                self.osd_state.zoom_level = self.render_engine.zoom_pan().zoom;
                self.needs_paused_redraw = true;
            }
            PlayerAction::ToggleOsd => {
                self.osd_state.toggle_stats();
                if !self.osd_state.show_stats {
                    self.needs_paused_redraw = true;
                }
            }
            PlayerAction::ToggleBottomBar => self.osd_state.toggle_bottom_bar(),
            PlayerAction::ToggleHelp => {
                self.osd_state.show_help = !self.osd_state.show_help;
                if self.osd_state.show_help {
                    self.osd_state.help_scroll = 0;
                    self.osd_state.show_lut_menu = false;
                    self.subtitle_state.show_menu = false;
                    self.needs_paused_redraw = true;
                } else {
                    self.clear_kitty_and_screen(false, writer)?;
                }
            }
            PlayerAction::ResetState => {
                self.render_engine.reset_filter();
                self.osd_state.filter_label = None;
                self.render_engine.set_transform(self.default_transform);
                self.update_transform_label(self.default_transform);
                self.render_engine.set_fit_mode(FitMode::Contain);
                self.render_engine.zoom_pan_mut().reset();
                self.osd_state.zoom_mode = false;
                self.osd_state.zoom_level = 1.0;
                self.speed = 1.0;
                self.clock.set_speed(1.0);
                pipeline.set_speed(1.0);
                self.osd_state.speed = 1.0;
                self.ab_loop_a = None;
                self.ab_loop_b = None;
                self.osd_state.ab_loop = (None, None);
                self.osd_state.trigger_notice(self.i18n().tr("notice.reset"));
            }
            PlayerAction::GotoTime => {
                self.osd_state.goto_input = Some(String::new());
                self.needs_paused_redraw = true;
            }
            PlayerAction::CommandPrompt => {
                self.osd_state.command_input = Some(String::new());
                self.command_history_idx = None;
                self.needs_paused_redraw = true;
            }
            PlayerAction::AbLoop => self.handle_ab_loop(pipeline),
            PlayerAction::AdjustSpeed(delta) => {
                let next = apply_speed_delta(self.speed, delta as f64);
                self.set_playback_speed(pipeline, next);
            }
            PlayerAction::SetSpeed(target) => {
                let next = (target as f64).clamp(0.20, 4.00);
                self.set_playback_speed(pipeline, next);
            }
            PlayerAction::SpeedUp => {
                let next = apply_speed_delta(self.speed, self.settings.speed_step as f64);
                self.set_playback_speed(pipeline, next);
            }
            PlayerAction::SpeedDown => {
                let next = apply_speed_delta(self.speed, -(self.settings.speed_step as f64));
                self.set_playback_speed(pipeline, next);
            }
            PlayerAction::SpeedReset => self.set_playback_speed(pipeline, 1.0),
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
        Ok(false)
    }

    fn handle_back_or_close<W: Write>(&mut self, writer: &mut W) -> Result<()> {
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
            self.clear_kitty_and_screen(true, writer)?;
        } else if self.osd_state.show_help {
            self.osd_state.show_help = false;
            self.clear_kitty_and_screen(false, writer)?;
        } else if self.osd_state.show_stats {
            self.osd_state.show_stats = false;
            self.needs_paused_redraw = true;
        } else if self.osd_state.show_bottom_bar {
            self.osd_state.show_bottom_bar = false;
        } else if self.osd_state.active_popup.is_some() && !self.osd_state.paused {
            self.osd_state.active_popup = None;
        }
        Ok(())
    }

    fn handle_toggle_hwdec(&mut self, pipeline: &PlaybackPipeline) {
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
            (crate::config::HwdecMode::No, false, true) => self.i18n().tr("notice.hwdec_sw_saved"),
            (crate::config::HwdecMode::No, false, false) => {
                self.i18n().tr("notice.hwdec_sw_save_err")
            }
            (crate::config::HwdecMode::No, true, _) => self.i18n().tr("notice.hwdec_sw_temp"),
            (_, false, true) => self.i18n().tr("notice.hwdec_hw_saved"),
            (_, false, false) => self.i18n().tr("notice.hwdec_hw_save_err"),
            (_, true, _) => self.i18n().tr("notice.hwdec_hw_temp"),
        };
        self.osd_state.trigger_notice(notice);
    }

    fn handle_toggle_subtitles(&mut self) {
        if self.subtitle_state.is_active() {
            self.subtitle_state.disable_track();
            self.needs_paused_redraw = true;
            self.osd_state
                .trigger_notice(self.i18n().sub_disabled_notice());
            return;
        }
        let Some(idx) = self
            .subtitle_state
            .active_track
            .or_else(|| (self.subtitle_state.matched_count > 0).then_some(0))
        else {
            self.osd_state
                .trigger_notice(self.i18n().sub_none_detected());
            return;
        };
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

    fn handle_ab_loop(&mut self, pipeline: &PlaybackPipeline) {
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

    fn update_transform_label(&mut self, tf: VideoTransform) {
        self.needs_paused_redraw = true;
        self.osd_state.transform_label = if tf.is_identity() {
            None
        } else {
            Some(tf.label(self.lang))
        };
    }

    fn set_playback_speed(&mut self, pipeline: &PlaybackPipeline, speed: f64) {
        self.speed = speed;
        self.clock.set_speed(speed);
        pipeline.set_speed(speed);
        self.osd_state.speed = speed;
        self.osd_state.trigger_speed(speed);
    }

    pub(super) fn load_external_subtitle(&mut self, path: &Path) {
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
                self.osd_state
                    .trigger_notice(err.format_message(self.i18n()));
            }
        }
    }

    pub(super) fn apply_sub_delay_delta(&mut self, delta: f64) {
        let next = ((self.subtitle_state.delay_secs + delta) * 1000.0).round() / 1000.0;
        self.subtitle_state.delay_secs = next.clamp(-60.0, 60.0);
        self.subtitle_state.invalidate_cache();
        let ms = (self.subtitle_state.delay_secs * 1000.0).round() as i64;
        self.osd_state
            .trigger_notice(self.i18n().sub_delay_notice(self.subtitle_state.delay_secs, ms));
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
