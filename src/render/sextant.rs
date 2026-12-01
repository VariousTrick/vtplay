// 24位真彩色 Unicode 六分块（Sextants 2x3）字符渲染器
// 每个终端字符格编码 2x3 = 6 个实心子像素（Unicode 13.0 U+1FB00..U+1FB3B + 块字符），
// 通过前景/背景双色聚类在无图形协议终端（VSCode/SSH/tmux）下实现比半块高 3 倍的实心分辨率
use crate::error::Result;
use crate::render::Layout;
use crate::render::buffer::RgbFrame;
use std::fmt::Write as FmtWrite;
use std::io::Write;

pub struct SextantRenderer {
    scratch_buf: String,
}

impl SextantRenderer {
    pub fn new() -> Self {
        Self {
            scratch_buf: String::with_capacity(512 * 1024),
        }
    }

    pub fn render<W: Write>(
        &mut self,
        frame: &RgbFrame,
        layout: &Layout,
        writer: &mut W,
    ) -> Result<()> {
        if layout.term_w == 0 || layout.term_h == 0 || frame.width == 0 || frame.height == 0 {
            return Ok(());
        }

        self.scratch_buf.clear();

        let start_row = (layout.pad_y as usize) + 1;
        let start_col = (layout.pad_x as usize) + 1;
        let cell_w = (layout.render_cols as usize).min((frame.width as usize) / 2);
        let cell_h = (layout.render_rows as usize).min((frame.height as usize) / 3);
        let stride = (frame.width as usize) * 3;
        let data = &frame.data;

        for cy in 0..cell_h {
            let row = start_row + cy;
            let _ = write!(
                self.scratch_buf,
                "\x1b[{row};1H\x1b[2K\x1b[{row};{start_col}H"
            );

            let py_base = cy * 3;
            let mut last_fg: Option<(u8, u8, u8)> = None;
            let mut last_bg: Option<(u8, u8, u8)> = None;

            for cx in 0..cell_w {
                let px_base = cx * 2;
                let mut pixels = [(0u8, 0u8, 0u8); 6];
                let mut lumas = [0u16; 6];
                let mut min_l = u16::MAX;
                let mut max_l = 0u16;

                for dy in 0..3 {
                    let row_off = (py_base + dy) * stride;
                    for dx in 0..2 {
                        let off = row_off + (px_base + dx) * 3;
                        let (r, g, b) = if off + 2 < data.len() {
                            (data[off], data[off + 1], data[off + 2])
                        } else {
                            (0, 0, 0)
                        };
                        let idx = dy * 2 + dx;
                        pixels[idx] = (r, g, b);
                        let luma = (77 * (r as u16) + 150 * (g as u16) + 29 * (b as u16)) >> 8;
                        lumas[idx] = luma;
                        if luma < min_l {
                            min_l = luma;
                        }
                        if luma > max_l {
                            max_l = luma;
                        }
                    }
                }

                let mid = (min_l + max_l) / 2;
                let mut mask: u8 = 0;
                let (mut fr, mut fg_sum, mut fb, mut f_cnt) = (0u32, 0u32, 0u32, 0u32);
                let (mut br, mut bg_sum, mut bb, mut b_cnt) = (0u32, 0u32, 0u32, 0u32);

                for idx in 0..6 {
                    let (r, g, b) = pixels[idx];
                    if lumas[idx] > mid {
                        mask |= 1 << idx;
                        fr += r as u32;
                        fg_sum += g as u32;
                        fb += b as u32;
                        f_cnt += 1;
                    } else {
                        br += r as u32;
                        bg_sum += g as u32;
                        bb += b as u32;
                        b_cnt += 1;
                    }
                }

                let bg = if b_cnt > 0 {
                    (
                        (br / b_cnt) as u8,
                        (bg_sum / b_cnt) as u8,
                        (bb / b_cnt) as u8,
                    )
                } else {
                    (0, 0, 0)
                };
                let fg = if f_cnt > 0 {
                    (
                        (fr / f_cnt) as u8,
                        (fg_sum / f_cnt) as u8,
                        (fb / f_cnt) as u8,
                    )
                } else {
                    bg
                };

                let ch = sextant_char(mask);
                if mask == 0 {
                    if last_bg != Some(bg) {
                        let _ = write!(self.scratch_buf, "\x1b[48;2;{};{};{}m", bg.0, bg.1, bg.2);
                        last_bg = Some(bg);
                    }
                } else if mask == 63 {
                    if last_fg != Some(fg) {
                        let _ = write!(self.scratch_buf, "\x1b[38;2;{};{};{}m", fg.0, fg.1, fg.2);
                        last_fg = Some(fg);
                    }
                } else {
                    if last_fg != Some(fg) {
                        let _ = write!(self.scratch_buf, "\x1b[38;2;{};{};{}m", fg.0, fg.1, fg.2);
                        last_fg = Some(fg);
                    }
                    if last_bg != Some(bg) {
                        let _ = write!(self.scratch_buf, "\x1b[48;2;{};{};{}m", bg.0, bg.1, bg.2);
                        last_bg = Some(bg);
                    }
                }
                self.scratch_buf.push(ch);
            }

            self.scratch_buf.push_str("\x1b[0m");
        }

        let end_row = start_row + cell_h;
        for r in end_row..=(layout.term_h as usize) {
            let _ = write!(self.scratch_buf, "\x1b[{r};1H\x1b[2K");
        }

        writer.write_all(self.scratch_buf.as_bytes())?;
        Ok(())
    }
}

/// 将 6-bit 子像素掩码（bit0=(0,0) .. bit5=(1,2)）映射为 Unicode 13.0 六分块字符
pub fn sextant_char(mask: u8) -> char {
    match mask {
        0 => ' ',
        21 => '▌',
        42 => '▐',
        63 => '█',
        m => {
            let m32 = m as u32;
            let offset = m32 - 1 - u32::from(m > 21) - u32::from(m > 42);
            char::from_u32(0x1FB00 + offset).unwrap_or(' ')
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sextant_char_mapping_boundaries() {
        assert_eq!(sextant_char(0), ' ');
        assert_eq!(sextant_char(1), '\u{1FB00}');
        assert_eq!(sextant_char(21), '▌');
        assert_eq!(sextant_char(22), '\u{1FB14}');
        assert_eq!(sextant_char(42), '▐');
        assert_eq!(sextant_char(43), '\u{1FB28}');
        assert_eq!(sextant_char(62), '\u{1FB3B}');
        assert_eq!(sextant_char(63), '█');
    }

    #[test]
    fn test_sextant_renders_two_tone_cell() {
        let mut renderer = SextantRenderer::new();
        let mut data = vec![0u8; 2 * 3 * 3];
        // 上排 2 像素设为亮白，下面 4 像素保持纯黑 -> mask = 0b000011 = 3
        data[0..6].fill(255);
        let frame = RgbFrame {
            width: 2,
            height: 3,
            data,
            pts: 0.0,
        };
        let layout = Layout {
            render_cols: 1,
            render_rows: 1,
            pad_x: 0,
            pad_y: 0,
            term_w: 1,
            term_h: 1,
        };
        let mut out = Vec::new();
        renderer.render(&frame, &layout, &mut out).unwrap();
        let s = String::from_utf8(out).unwrap();
        assert!(s.contains(sextant_char(3)));
        assert!(s.contains("38;2;255;255;255"));
        assert!(s.contains("48;2;0;0;0"));
    }
}
