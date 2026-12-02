// 应用渲染辅助模块（布局计算、OSD/浮层渲染、外挂字幕渲染、暂停态双线性缩放）
use super::App;
use crate::config::RenderMode;
use crate::core::pipeline::PlaybackPipeline;
use crate::error::Result;
use crate::render::{Layout, buffer::RgbFrame};
use crate::subtitle::SubtitleRenderKey;
use crate::tui::{OsdState, text_width::str_width};
use crossterm::terminal;
use std::io::Write;

pub(super) const KITTY_SUBTITLE_ID: u32 = 9003;

impl App {
    pub(super) fn non_kitty_diag_rows(&self) -> u16 {
        if self.osd_state.show_stats && self.render_engine.current_mode() != RenderMode::Kitty {
            OsdState::NON_KITTY_DIAG_ROWS
        } else {
            0
        }
    }

    pub(super) fn non_kitty_sub_rows(&self, term_h: u16) -> u16 {
        if self.subtitle_state.is_active()
            && self.render_engine.current_mode() != RenderMode::Kitty
            && term_h >= 6
        {
            2
        } else {
            0
        }
    }

    pub(super) fn render_active_overlays<W: Write>(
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
    pub(super) fn calculate_contain_layout(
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
        let font_aspect = terminal_cell_aspect().unwrap_or(1.8);

        // 视口物理几何纵横比
        let term_aspect = max_cols / (max_rows * font_aspect);

        // 严格遵循 Aspect Ratio Contain（保持原画比例，等比最大化铺满）：
        // 当视口偏宽时：高度必然 100% 顶满整个视口，pad_y 严格为 0；
        // 当视口偏高时：宽度必然 100% 顶满整个视口，pad_x 严格为 0。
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
                // 现代高清屏（1080p HiDPI / 2K / 4K）单字符物理宽度通常为 18~24 像素，
                // 保留足够超采样细节以维持清晰度。
                let est_col_width = terminal_cell_width_px(12, 48).unwrap_or(18);
                let viewport_px = render_cols as u32 * est_col_width;
                let raw_w = viewport_px.clamp(1280.min(disp_w), disp_w).max(2);
                let px_w = (raw_w & !1).max(2);
                let raw_h = ((px_w as f64) / vid_aspect).round() as u32;
                let px_h = (raw_h & !1).max(2);
                (px_w, px_h)
            }
            RenderMode::Sixel => {
                let est_col_width = terminal_cell_width_px(8, 24).unwrap_or(10);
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
            RenderMode::HalfBlock | _ => {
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

    pub(super) fn render_osd<W: Write>(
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

    fn clear_kitty_subtitles<W: Write>(&mut self, writer: &mut W) -> Result<()> {
        if self.subtitle_state.kitty_visible {
            write!(writer, "\x1b_Ga=d,d=I,i={KITTY_SUBTITLE_ID},q=2\x1b\\")?;
            self.subtitle_state.kitty_visible = false;
        }
        Ok(())
    }

    fn clear_text_subtitles<W: Write>(&mut self, writer: &mut W) -> Result<()> {
        if let Some((r1, r2)) = self.subtitle_state.text_visible_rows.take() {
            write!(writer, "\x1b[0m\x1b[{r1};1H\x1b[2K\x1b[{r2};1H\x1b[2K")?;
            self.playlist.invalidate_cache();
        }
        Ok(())
    }

    /// 按当前视频 PTS 渲染外挂字幕；无字幕或与上一帧内容一致时零开销跳过
    pub(super) fn render_subtitles<W: Write>(
        &mut self,
        avail_w: u16,
        term_h: u16,
        pts_secs: f64,
        writer: &mut W,
    ) -> Result<()> {
        if !self.subtitle_state.is_active() {
            self.clear_kitty_subtitles(writer)?;
            self.clear_text_subtitles(writer)?;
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
            self.clear_kitty_subtitles(writer)?;
            self.clear_text_subtitles(writer)?;
            return Ok(());
        }

        if mode == RenderMode::Kitty {
            self.clear_text_subtitles(writer)?;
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
            return Ok(());
        }

        self.clear_kitty_subtitles(writer)?;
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
        Ok(())
    }
}

fn terminal_cell_aspect() -> Option<f64> {
    let ws = terminal::window_size().ok()?;
    if ws.columns == 0 || ws.rows == 0 || ws.width == 0 || ws.height == 0 {
        return None;
    }
    let cell_w = ws.width as f64 / ws.columns as f64;
    let cell_h = ws.height as f64 / ws.rows as f64;
    if cell_w > 0.0 && cell_h > 0.0 {
        Some((cell_h / cell_w).clamp(1.4, 2.4))
    } else {
        None
    }
}

fn terminal_cell_width_px(min_px: u16, max_px: u16) -> Option<u32> {
    let ws = terminal::window_size().ok()?;
    if ws.columns == 0 || ws.width == 0 {
        return None;
    }
    Some((ws.width / ws.columns).clamp(min_px, max_px) as u32)
}

/// 暂停状态下尺寸/模式变更时的轻量双线性 RGB 缩放，确保静止帧即时适配新布局且不触发 Seek 跳帧
pub(super) fn resize_rgb_bilinear(src: &RgbFrame, dst_w: u32, dst_h: u32) -> RgbFrame {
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
