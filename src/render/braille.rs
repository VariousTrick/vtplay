// 24位真彩色盲文点阵（Braille 2x4）超清字符渲染器
// 每个终端字符格映射 2x4 = 8 个子像素（Unicode U+2800..U+28FF），配合 Bayer 有序抖动算法，纯字符分辨率较 HalfBlock 提升 4 倍
use crate::error::Result;
use crate::render::buffer::RgbFrame;
use crate::render::Layout;
use std::fmt::Write as FmtWrite;
use std::io::Write;

/// Unicode 盲文点阵位掩码表 [dy][dx]（dx ∈ 0..2, dy ∈ 0..4）
const BRAILLE_BITS: [[u8; 2]; 4] = [
    [0x01, 0x08],
    [0x02, 0x10],
    [0x04, 0x20],
    [0x40, 0x80],
];

/// 2x4 Bayer 有序抖动阈值矩阵（0..255 均匀分布 8 级亮度门限）
const BAYER_2X4: [[u16; 2]; 4] = [
    [16, 144],
    [208, 80],
    [48, 176],
    [240, 112],
];

/// 盲文点阵像素渲染器
pub struct BrailleRenderer {
    scratch_buf: String,
}

impl BrailleRenderer {
    pub fn new() -> Self {
        Self {
            scratch_buf: String::with_capacity(512 * 1024),
        }
    }

    /// 将图像渲染为 24 位真彩色盲文点阵 ANSI 字符串（按 Layout 绝对坐标输出）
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
        let cell_h = (layout.render_rows as usize).min((frame.height as usize) / 4);

        // 1. 顶部留白空行清除
        for r in 1..start_row {
            let _ = write!(self.scratch_buf, "\x1b[{r};1H\x1b[2K");
        }

        // 2. 主体 2x4 盲文点阵编码
        self.encode_braille(frame, cell_w, cell_h, start_row, start_col);

        // 3. 底部留白空行清除
        let end_row = start_row + cell_h;
        for r in end_row..=(layout.term_h as usize) {
            let _ = write!(self.scratch_buf, "\x1b[{r};1H\x1b[2K");
        }

        writer.write_all(self.scratch_buf.as_bytes())?;
        Ok(())
    }

    /// 核心 2x4 盲文编码循环（有序抖动二值化 + 亮区平均真彩色 + 前景色去重）
    fn encode_braille(
        &mut self,
        frame: &RgbFrame,
        width: usize,
        height: usize,
        start_row: usize,
        start_col: usize,
    ) {
        let frame_w = frame.width as usize;
        let frame_len = frame.data.len();

        for cell_y in 0..height {
            let row = start_row + cell_y;
            let _ = write!(self.scratch_buf, "\x1b[{row};{start_col}H");
            let mut last_fg: Option<(u8, u8, u8)> = None;
            let base_y = cell_y * 4;

            for cell_x in 0..width {
                let base_x = cell_x * 2;
                let mut mask: u8 = 0;
                let mut sum_r: u32 = 0;
                let mut sum_g: u32 = 0;
                let mut sum_b: u32 = 0;
                let mut on_count: u32 = 0;

                for dy in 0..4 {
                    let py = base_y + dy;
                    let row_offset = py * frame_w * 3;
                    for dx in 0..2 {
                        let idx = row_offset + (base_x + dx) * 3;
                        if idx + 2 >= frame_len {
                            continue;
                        }
                        let r = frame.data[idx] as u16;
                        let g = frame.data[idx + 1] as u16;
                        let b = frame.data[idx + 2] as u16;
                        // 快速感知亮度近似 (0..255)
                        let luma = (77 * r + 150 * g + 29 * b) >> 8;

                        if luma > BAYER_2X4[dy][dx] {
                            mask |= BRAILLE_BITS[dy][dx];
                            sum_r += r as u32;
                            sum_g += g as u32;
                            sum_b += b as u32;
                            on_count += 1;
                        }
                    }
                }

                if on_count == 0 {
                    self.scratch_buf.push(' ');
                    continue;
                }

                let fg = (
                    (sum_r / on_count) as u8,
                    (sum_g / on_count) as u8,
                    (sum_b / on_count) as u8,
                );

                if last_fg != Some(fg) {
                    let _ = write!(self.scratch_buf, "\x1b[38;2;{};{};{}m", fg.0, fg.1, fg.2);
                    last_fg = Some(fg);
                }

                let ch = char::from_u32(0x2800 + (mask as u32)).unwrap_or(' ');
                self.scratch_buf.push(ch);
            }
        }

        self.scratch_buf.push_str("\x1b[0m");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_braille_encodes_white_and_black_cells() {
        let mut renderer = BrailleRenderer::new();
        // 4x4 图像：左侧 2x4 全白（所有 8 点亮），右侧 2x4 全黑（空格）
        let mut data = vec![0u8; 4 * 4 * 3];
        for y in 0..4 {
            for x in 0..2 {
                let idx = (y * 4 + x) * 3;
                data[idx] = 255;
                data[idx + 1] = 255;
                data[idx + 2] = 255;
            }
        }
        let frame = RgbFrame {
            width: 4,
            height: 4,
            data,
            pts: 0.0,
        };
        let layout = Layout {
            render_cols: 2,
            render_rows: 1,
            pad_x: 0,
            pad_y: 0,
            term_w: 2,
            term_h: 1,
        };
        let mut out = Vec::new();
        renderer.render(&frame, &layout, &mut out).unwrap();
        let s = String::from_utf8(out).unwrap();
        assert!(s.contains('⣿'), "expected full braille block ⣿ in {:?}", s);
        assert!(s.contains(' '), "expected space for black block in {:?}", s);
    }
}
