// Kitty 图形协议真像素 OSD 渲染器（基于 fontdue 矢量光栅化 + 描边抗锯齿，无死黑背景框）
use crate::render::kitty::fast_base64_encode_into;
use fontdue::{Font, FontSettings};
use std::fmt::Write as FmtWrite;
use std::fs;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OsdPosition {
    #[default]
    TopLeft,
    TopRight,
}

impl OsdPosition {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TopLeft => "top-left",
            Self::TopRight => "top-right",
        }
    }

    pub fn display_name(self, lang: crate::i18n::Lang) -> &'static str {
        let zh = lang == crate::i18n::Lang::ZhCn;
        match self {
            Self::TopLeft => {
                if zh { "左上角" } else { "Top-Left" }
            }
            Self::TopRight => {
                if zh { "右上角" } else { "Top-Right" }
            }
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "top-left" | "topleft" | "left" => Some(Self::TopLeft),
            "top-right" | "topright" | "right" => Some(Self::TopRight),
            _ => None,
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::TopLeft => Self::TopRight,
            Self::TopRight => Self::TopLeft,
        }
    }
}

const LATIN_FONT_CANDIDATES: &[&str] = &[
    "/usr/share/fonts/noto/NotoSans-Medium.ttf",
    "/usr/share/fonts/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/TTF/DejaVuSans.ttf",
    "/usr/share/fonts/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/liberation/LiberationSans-Regular.ttf",
];

const CJK_FONT_CANDIDATES: &[&str] = &[
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/wenquanyi/wqy-microhei/wqy-microhei.ttc",
];

pub struct PixelFontRenderer {
    font_spec: String,
    primary_font: Option<Font>,
    primary_attempted: bool,
    cjk_font: Option<Font>,
    cjk_attempted: bool,
    b64_buf: Vec<u8>,
}

impl Default for PixelFontRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl PixelFontRenderer {
    pub fn new() -> Self {
        Self::with_font("")
    }

    /// 仅记录字体配置，延迟到首次 Kitty 气泡渲染时再按需加载，保证启动 0 字体 IO 开销
    pub fn with_font(font_spec: &str) -> Self {
        Self {
            font_spec: font_spec.trim().to_string(),
            primary_font: None,
            primary_attempted: false,
            cjk_font: None,
            cjk_attempted: false,
            b64_buf: Vec::with_capacity(64 * 1024),
        }
    }

    fn ensure_primary(&mut self) -> Option<&Font> {
        if !self.primary_attempted {
            self.primary_attempted = true;
            self.primary_font = load_primary_font(&self.font_spec);
        }
        self.primary_font.as_ref()
    }

    fn ensure_cjk(&mut self) -> Option<&Font> {
        if !self.cjk_attempted {
            self.cjk_attempted = true;
            self.cjk_font = load_cjk_fallback_font();
        }
        self.cjk_font.as_ref()
    }

    #[allow(dead_code)]
    pub fn is_available(&mut self) -> bool {
        self.ensure_primary().is_some()
    }

    /// 将文本光栅化为 1:1 网格像素对齐的透明底黑描边 RGBA 图像，并编码为 Kitty 图形协议序列
    #[allow(clippy::too_many_arguments)]
    pub fn render_toast_kitty(
        &mut self,
        image_id: u32,
        text: &str,
        font_size: f32,
        rgb: [u8; 3],
        position: OsdPosition,
        avail_w: u16,
        cell_px: (u16, u16),
    ) -> Option<String> {
        if self.ensure_primary().is_none() {
            return None;
        }
        let needs_cjk = {
            let primary = self.primary_font.as_ref()?;
            text.chars()
                .any(|ch| !ch.is_ascii() && primary.lookup_glyph_index(ch) == 0)
        };
        if needs_cjk {
            let _ = self.ensure_cjk();
        }

        let primary = self.primary_font.as_ref()?;
        let cjk = self.cjk_font.as_ref();
        let px_size = font_size.clamp(14.0, 64.0);
        let pad_x = 10i32;
        let pad_y = 6i32;

        // 1. 先量测总宽高与每个字形度量（西文优先用主字体，缺字时自动回退 CJK 字体）
        let mut glyphs = Vec::with_capacity(text.chars().count());
        let mut cursor_x = 0i32;
        let mut max_ascent = (px_size * 0.85) as i32;
        let mut max_descent = (px_size * 0.25) as i32;

        for ch in text.chars() {
            let font = if primary.lookup_glyph_index(ch) != 0 {
                primary
            } else if let Some(fallback) = cjk {
                fallback
            } else {
                primary
            };
            let (metrics, bitmap) = font.rasterize(ch, px_size);
            let advance = (metrics.advance_width.ceil() as i32).max(1);
            let top = metrics.ymin + metrics.height as i32;
            if top > max_ascent {
                max_ascent = top;
            }
            if -metrics.ymin > max_descent {
                max_descent = -metrics.ymin;
            }
            glyphs.push((cursor_x, metrics, bitmap));
            cursor_x += advance;
        }

        let content_w = (cursor_x + pad_x * 2 + 4).max(16) as usize;
        let content_h = (max_ascent + max_descent + pad_y * 2 + 4).max(16) as usize;

        // 2. 将画布尺寸严格对齐到整格终端像素 (cols*cw x rows*ch)，确保 Kitty/Ghostty 1:1 无拉伸锐利显示
        let cw = cell_px.0.max(6) as usize;
        let ch = cell_px.1.max(12) as usize;
        let cols = ((content_w + cw - 1) / cw)
            .max(1)
            .min(avail_w.saturating_sub(2) as usize) as u16;
        let rows = ((content_h + ch - 1) / ch).max(1).min(6) as u16;
        let img_w = (cols as usize * cw).max(content_w);
        let img_h = (rows as usize * ch).max(content_h);
        let baseline_y = pad_y + max_ascent;

        let mut rgba = vec![0u8; img_w * img_h * 4];

        // 3. 绘制 8 邻域均匀黑描边（保证任意亮暗背景下均清晰锐利）
        for (gx, metrics, bitmap) in &glyphs {
            if metrics.width == 0 || metrics.height == 0 {
                continue;
            }
            let base_x = pad_x + gx + metrics.xmin;
            let base_y = baseline_y - metrics.ymin - metrics.height as i32;
            for (dy, row) in bitmap.chunks_exact(metrics.width).enumerate() {
                for (dx, &cov) in row.iter().enumerate() {
                    if cov == 0 {
                        continue;
                    }
                    let shadow_a = ((cov as u16 * 230) / 255) as u8;
                    for (ox, oy) in [
                        (-1, -1),
                        (0, -1),
                        (1, -1),
                        (-1, 0),
                        (1, 0),
                        (-1, 1),
                        (0, 1),
                        (1, 1),
                    ] {
                        blend_px(
                            &mut rgba,
                            img_w,
                            img_h,
                            base_x + dx as i32 + ox,
                            base_y + dy as i32 + oy,
                            [6, 8, 12],
                            shadow_a,
                        );
                    }
                }
            }
        }

        // 4. 叠加前景矢量字形
        for (gx, metrics, bitmap) in &glyphs {
            if metrics.width == 0 || metrics.height == 0 {
                continue;
            }
            let base_x = pad_x + gx + metrics.xmin;
            let base_y = baseline_y - metrics.ymin - metrics.height as i32;
            for (dy, row) in bitmap.chunks_exact(metrics.width).enumerate() {
                for (dx, &cov) in row.iter().enumerate() {
                    if cov == 0 {
                        continue;
                    }
                    blend_px(
                        &mut rgba,
                        img_w,
                        img_h,
                        base_x + dx as i32,
                        base_y + dy as i32,
                        rgb,
                        cov,
                    );
                }
            }
        }

        let start_col = match position {
            OsdPosition::TopLeft => 2,
            OsdPosition::TopRight => avail_w.saturating_sub(cols + 1).max(1),
        };

        self.encode_kitty_rgba(image_id, &rgba, img_w, img_h, cols, rows, 2, start_col)
    }

    /// 将多行居中的外挂字幕光栅化为 1:1 网格对齐的透明底黑描边 RGBA 图像（Kitty 协议）
    #[allow(clippy::too_many_arguments)]
    pub fn render_subtitle_kitty(
        &mut self,
        image_id: u32,
        lines: &[String],
        font_size: f32,
        rgb: [u8; 3],
        avail_w: u16,
        bottom_row: u16,
        cell_px: (u16, u16),
    ) -> Option<String> {
        if lines.is_empty() || avail_w < 8 || bottom_row < 2 {
            return None;
        }
        if self.ensure_primary().is_none() {
            return None;
        }
        let needs_cjk = {
            let primary = self.primary_font.as_ref()?;
            lines.iter().any(|line| {
                line.chars()
                    .any(|ch| !ch.is_ascii() && primary.lookup_glyph_index(ch) == 0)
            })
        };
        if needs_cjk {
            let _ = self.ensure_cjk();
        }

        let primary = self.primary_font.as_ref()?;
        let cjk = self.cjk_font.as_ref();
        let px_size = font_size.clamp(16.0, 72.0);
        let pad_x = 12i32;
        let pad_y = 6i32;
        let line_gap = (px_size * 0.22).round() as i32;

        let mut measured_lines = Vec::with_capacity(lines.len());
        let mut max_line_w = 0i32;
        let mut max_ascent = (px_size * 0.85) as i32;
        let mut max_descent = (px_size * 0.25) as i32;

        for line in lines {
            let mut glyphs = Vec::with_capacity(line.chars().count());
            let mut cursor_x = 0i32;
            for ch in line.chars() {
                let font = if primary.lookup_glyph_index(ch) != 0 {
                    primary
                } else if let Some(fallback) = cjk {
                    fallback
                } else {
                    primary
                };
                let (metrics, bitmap) = font.rasterize(ch, px_size);
                let advance = (metrics.advance_width.ceil() as i32).max(1);
                let top = metrics.ymin + metrics.height as i32;
                if top > max_ascent {
                    max_ascent = top;
                }
                if -metrics.ymin > max_descent {
                    max_descent = -metrics.ymin;
                }
                glyphs.push((cursor_x, metrics, bitmap));
                cursor_x += advance;
            }
            if cursor_x > max_line_w {
                max_line_w = cursor_x;
            }
            measured_lines.push((cursor_x, glyphs));
        }

        let line_h = max_ascent + max_descent;
        let total_lines = measured_lines.len() as i32;
        let content_w = (max_line_w + pad_x * 2 + 4).max(16) as usize;
        let content_h =
            (total_lines * line_h + (total_lines - 1).max(0) * line_gap + pad_y * 2 + 4).max(16)
                as usize;

        let cw = cell_px.0.max(6) as usize;
        let ch = cell_px.1.max(12) as usize;
        let cols = ((content_w + cw - 1) / cw)
            .max(1)
            .min(avail_w.saturating_sub(2).max(1) as usize) as u16;
        let rows = ((content_h + ch - 1) / ch).max(1).min(8) as u16;
        let img_w = (cols as usize * cw).max(content_w);
        let img_h = (rows as usize * ch).max(content_h);

        let mut rgba = vec![0u8; img_w * img_h * 4];
        for (line_idx, (line_w, glyphs)) in measured_lines.iter().enumerate() {
            let line_x_offset = ((img_w as i32 - *line_w) / 2).max(pad_x);
            let baseline_y = pad_y + max_ascent + (line_idx as i32) * (line_h + line_gap);
            draw_glyphs_outlined(&mut rgba, img_w, img_h, line_x_offset, baseline_y, glyphs, rgb);
        }

        let start_col = avail_w.saturating_sub(cols) / 2 + 1;
        let start_row = bottom_row.saturating_sub(rows).saturating_add(1).max(1);
        self.encode_kitty_rgba(
            image_id, &rgba, img_w, img_h, cols, rows, start_row, start_col,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_kitty_rgba(
        &mut self,
        image_id: u32,
        rgba: &[u8],
        img_w: usize,
        img_h: usize,
        cols: u16,
        rows: u16,
        start_row: u16,
        start_col: u16,
    ) -> Option<String> {
        self.b64_buf.clear();
        fast_base64_encode_into(rgba, &mut self.b64_buf);
        let b64_str = std::str::from_utf8(&self.b64_buf).ok()?;

        let mut out = String::with_capacity(b64_str.len() + 128);
        let total = b64_str.len();
        let chunk = 4096usize;
        let mut offset = 0usize;
        let mut first = true;

        let _ = write!(out, "\x1b[{start_row};{start_col}H");
        while offset < total {
            let end = (offset + chunk).min(total);
            let m_flag = if end == total { 0 } else { 1 };
            if first {
                let _ = write!(
                    out,
                    "\x1b_Ga=T,f=32,i={image_id},s={img_w},v={img_h},c={cols},r={rows},z=1,C=1,q=2,m={m_flag};"
                );
                first = false;
            } else {
                let _ = write!(out, "\x1b_Gm={m_flag};");
            }
            out.push_str(&b64_str[offset..end]);
            out.push_str("\x1b\\");
            offset = end;
        }
        Some(out)
    }
}

fn draw_glyphs_outlined(
    rgba: &mut [u8],
    img_w: usize,
    img_h: usize,
    offset_x: i32,
    baseline_y: i32,
    glyphs: &[(i32, fontdue::Metrics, Vec<u8>)],
    rgb: [u8; 3],
) {
    for (gx, metrics, bitmap) in glyphs {
        if metrics.width == 0 || metrics.height == 0 {
            continue;
        }
        let base_x = offset_x + gx + metrics.xmin;
        let base_y = baseline_y - metrics.ymin - metrics.height as i32;
        for (dy, row) in bitmap.chunks_exact(metrics.width).enumerate() {
            for (dx, &cov) in row.iter().enumerate() {
                if cov == 0 {
                    continue;
                }
                let shadow_a = ((cov as u16 * 230) / 255) as u8;
                for (ox, oy) in [
                    (-1, -1),
                    (0, -1),
                    (1, -1),
                    (-1, 0),
                    (1, 0),
                    (-1, 1),
                    (0, 1),
                    (1, 1),
                ] {
                    blend_px(
                        rgba,
                        img_w,
                        img_h,
                        base_x + dx as i32 + ox,
                        base_y + dy as i32 + oy,
                        [6, 8, 12],
                        shadow_a,
                    );
                }
            }
        }
    }

    for (gx, metrics, bitmap) in glyphs {
        if metrics.width == 0 || metrics.height == 0 {
            continue;
        }
        let base_x = offset_x + gx + metrics.xmin;
        let base_y = baseline_y - metrics.ymin - metrics.height as i32;
        for (dy, row) in bitmap.chunks_exact(metrics.width).enumerate() {
            for (dx, &cov) in row.iter().enumerate() {
                if cov == 0 {
                    continue;
                }
                blend_px(
                    rgba,
                    img_w,
                    img_h,
                    base_x + dx as i32,
                    base_y + dy as i32,
                    rgb,
                    cov,
                );
            }
        }
    }
}

fn load_primary_font(spec: &str) -> Option<Font> {
    let trimmed = spec.trim();
    if !trimmed.is_empty() {
        let p = Path::new(trimmed);
        if p.is_file() {
            if let Some(f) = try_load_font_file(p, 0) {
                return Some(f);
            }
        }
        if let Some(f) = fc_match_font(trimmed) {
            return Some(f);
        }
    }

    for path in LATIN_FONT_CANDIDATES {
        if let Some(f) = try_load_font_file(Path::new(path), 0) {
            return Some(f);
        }
    }
    if let Some(f) = fc_match_font("sans-serif") {
        return Some(f);
    }
    load_cjk_fallback_font()
}

fn load_cjk_fallback_font() -> Option<Font> {
    if let Some(f) = fc_match_font(":lang=zh-cn") {
        return Some(f);
    }
    for path in CJK_FONT_CANDIDATES {
        if let Some(f) = try_load_font_file(Path::new(path), 0) {
            return Some(f);
        }
    }
    None
}

fn fc_match_font(pattern: &str) -> Option<Font> {
    let out = Command::new("fc-match")
        .args(["-f", "%{file}\n%{index}", pattern])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut lines = text.lines();
    let file = lines.next()?.trim();
    if file.is_empty() {
        return None;
    }
    let idx = lines
        .next()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .unwrap_or(0);
    try_load_font_file(Path::new(file), idx)
}

fn try_load_font_file(path: &Path, collection_index: u32) -> Option<Font> {
    let bytes = fs::read(path).ok()?;
    let settings = FontSettings {
        collection_index,
        scale: 40.0,
        ..FontSettings::default()
    };
    Font::from_bytes(bytes, settings).ok()
}

fn blend_px(rgba: &mut [u8], w: usize, h: usize, x: i32, y: i32, rgb: [u8; 3], a: u8) {
    if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 || a == 0 {
        return;
    }
    let idx = (y as usize * w + x as usize) * 4;
    let src_a = a as f32 / 255.0;
    let dst_a = rgba[idx + 3] as f32 / 255.0;
    let out_a = src_a + dst_a * (1.0 - src_a);
    if out_a <= 1e-5 {
        return;
    }
    for c in 0..3 {
        let src_c = rgb[c] as f32;
        let dst_c = rgba[idx + c] as f32;
        let out_c = (src_c * src_a + dst_c * dst_a * (1.0 - src_a)) / out_a;
        rgba[idx + c] = out_c.round().clamp(0.0, 255.0) as u8;
    }
    rgba[idx + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pixel_font_renders_if_system_font_exists() {
        let mut pf = PixelFontRenderer::new();
        if pf.is_available() {
            let seq = pf
                .render_toast_kitty(
                    9002,
                    "▶▶ +5s 00:12",
                    32.0,
                    [230, 235, 245],
                    OsdPosition::TopLeft,
                    120,
                    (10, 20),
                )
                .expect("Should render kitty toast");
            assert!(seq.contains("a=T,f=32,i=9002"));
        }
    }
}
