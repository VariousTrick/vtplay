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

    pub fn display_name(self) -> &'static str {
        match self {
            Self::TopLeft => "左上角",
            Self::TopRight => "右上角",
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

const FONT_CANDIDATES: &[&str] = &[
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/TTF/DejaVuSans.ttf",
    "/usr/share/fonts/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/liberation/LiberationSans-Regular.ttf",
];

pub struct PixelFontRenderer {
    font: Option<Font>,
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

    pub fn with_font(font_spec: &str) -> Self {
        let font = load_custom_or_system_font(font_spec);
        Self {
            font,
            b64_buf: Vec::with_capacity(64 * 1024),
        }
    }

    #[allow(dead_code)]
    pub fn is_available(&self) -> bool {
        self.font.is_some()
    }

    /// 将文本光栅化为透明底带柔和黑描边的 RGBA 像素图，并编码为 Kitty 图形协议序列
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
        let font = self.font.as_ref()?;
        let px_size = font_size.clamp(14.0, 64.0);
        let pad_x = 10i32;
        let pad_y = 6i32;

        // 1. 先量测总宽高与每个字形度量
        let mut glyphs = Vec::with_capacity(text.chars().count());
        let mut cursor_x = 0i32;
        let mut max_ascent = (px_size * 0.85) as i32;
        let mut max_descent = (px_size * 0.25) as i32;

        for ch in text.chars() {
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

        let img_w = (cursor_x + pad_x * 2 + 4).max(16) as usize;
        let img_h = (max_ascent + max_descent + pad_y * 2 + 4).max(16) as usize;
        let baseline_y = pad_y + max_ascent;

        let mut rgba = vec![0u8; img_w * img_h * 4];

        // 2. 先绘制柔和暗色描边/阴影（保证亮色视频背景下依然清晰，无需任何黑框底色）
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
                    let shadow_a = ((cov as u16 * 210) / 255) as u8;
                    for (ox, oy) in [(1, 1), (0, 1), (1, 0), (-1, 0), (0, -1)] {
                        blend_px(
                            &mut rgba,
                            img_w,
                            img_h,
                            base_x + dx as i32 + ox,
                            base_y + dy as i32 + oy,
                            [8, 10, 14],
                            shadow_a,
                        );
                    }
                }
            }
        }

        // 3. 叠加前景矢量字形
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

        // 4. 计算在视频区左上角或右上角占用的终端网格位置
        let cw = cell_px.0.max(6) as usize;
        let ch = cell_px.1.max(12) as usize;
        let cols = ((img_w + cw - 1) / cw)
            .max(1)
            .min(avail_w.saturating_sub(2) as usize) as u16;
        let rows = ((img_h + ch - 1) / ch).max(1).min(6) as u16;
        let start_col = match position {
            OsdPosition::TopLeft => 2,
            OsdPosition::TopRight => avail_w.saturating_sub(cols + 1).max(1),
        };

        self.b64_buf.clear();
        fast_base64_encode_into(&rgba, &mut self.b64_buf);
        let b64_str = std::str::from_utf8(&self.b64_buf).ok()?;

        let mut out = String::with_capacity(b64_str.len() + 128);
        let total = b64_str.len();
        let chunk = 4096usize;
        let mut offset = 0usize;
        let mut first = true;

        let _ = write!(out, "\x1b[2;{start_col}H");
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

fn load_custom_or_system_font(spec: &str) -> Option<Font> {
    let trimmed = spec.trim();
    if !trimmed.is_empty() {
        let p = Path::new(trimmed);
        if p.is_file() {
            if let Some(f) = try_load_font_file(p) {
                return Some(f);
            }
        }
        // 通过 fontconfig 按字体名称查找（仅启动时查询一次，零播放损耗）
        if let Ok(out) = Command::new("fc-match")
            .args(["-f", "%{file}", trimmed])
            .output()
        {
            if out.status.success() {
                let resolved = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !resolved.is_empty() {
                    if let Some(f) = try_load_font_file(Path::new(&resolved)) {
                        return Some(f);
                    }
                }
            }
        }
    }

    for path in FONT_CANDIDATES {
        if let Some(f) = try_load_font_file(Path::new(path)) {
            return Some(f);
        }
    }
    None
}

fn try_load_font_file(path: &Path) -> Option<Font> {
    let bytes = fs::read(path).ok()?;
    let settings = FontSettings {
        collection_index: 0,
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
