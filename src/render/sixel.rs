// 零外部依赖 Sixel 图形协议渲染器（带 DA1 终端能力探测 + 216 色有序抖动 + RLE 编码）
use crate::error::Result;
use crate::render::Layout;
use crate::render::buffer::RgbFrame;
use std::fmt::Write as FmtWrite;
use std::io::Write;
use std::time::{Duration, Instant};

const BAYER_4X4: [[i16; 4]; 4] = [
    [-15, 1, -11, 5],
    [9, -7, 13, -3],
    [-9, 7, -13, 3],
    [15, -1, 11, -5],
];

pub struct SixelRenderer {
    scratch_buf: String,
    indices_buf: Vec<u8>,
    band_masks_buf: Vec<u8>,
    sixel_supported: bool,
}

impl SixelRenderer {
    pub fn new() -> Self {
        Self {
            scratch_buf: String::with_capacity(512 * 1024),
            indices_buf: Vec::with_capacity(1280 * 720),
            band_masks_buf: Vec::with_capacity(216 * 1280),
            sixel_supported: false,
        }
    }

    /// 在终端 Raw Mode 下通过 Primary DA (`\x1b[c`) 探测终端是否声明支持 Sixel (属性 `4`)
    pub fn probe_sixel_support<W: Write>(&mut self, writer: &mut W) -> bool {
        if std::env::var("TERM_PROGRAM").map_or(false, |p| p == "vscode") {
            self.sixel_supported = false;
            return false;
        }
        let _ = write!(writer, "\x1b[c");
        let _ = writer.flush();

        let supported = poll_da1_sixel(Duration::from_millis(100));
        self.sixel_supported = supported;
        log::info!(
            "Sixel 图形协议探测结果: {}",
            if supported { "支持" } else { "不支持" }
        );
        supported
    }

    pub fn is_supported(&self) -> bool {
        self.sixel_supported
    }

    /// 将 RGB24 帧编码为 Sixel 转义序列并输出到终端指定居中位置
    pub fn render<W: Write>(
        &mut self,
        frame: &RgbFrame,
        layout: &Layout,
        writer: &mut W,
    ) -> Result<()> {
        if frame.width == 0
            || frame.height == 0
            || layout.render_cols == 0
            || layout.render_rows == 0
        {
            return Ok(());
        }

        let w = frame.width as usize;
        let h = frame.height as usize;
        let total = w * h;
        if frame.data.len() < total * 3 {
            return Ok(());
        }

        self.indices_buf.clear();
        self.indices_buf.resize(total, 0);
        let mut used_colors = [false; 216];

        for y in 0..h {
            let bayer_row = &BAYER_4X4[y & 3];
            let row_off = y * w;
            for x in 0..w {
                let dither = bayer_row[x & 3];
                let px = (row_off + x) * 3;
                let r = (frame.data[px] as i16 + dither).clamp(0, 255) as u16;
                let g = (frame.data[px + 1] as i16 + dither).clamp(0, 255) as u16;
                let b = (frame.data[px + 2] as i16 + dither).clamp(0, 255) as u16;

                let ri = ((r * 5 + 127) / 255) as u8;
                let gi = ((g * 5 + 127) / 255) as u8;
                let bi = ((b * 5 + 127) / 255) as u8;
                let idx = ri * 36 + gi * 6 + bi;
                self.indices_buf[row_off + x] = idx;
                used_colors[idx as usize] = true;
            }
        }

        self.scratch_buf.clear();
        let start_row = layout.pad_y + 1;
        let start_col = layout.pad_x + 1;
        let _ = write!(
            self.scratch_buf,
            "\x1b[{start_row};{start_col}H\x1bPq\"1;1;{w};{h}"
        );

        // 仅写入当前帧实际用到的调色板颜色
        for (idx, &used) in used_colors.iter().enumerate() {
            if !used {
                continue;
            }
            let ri = (idx / 36) * 20;
            let gi = ((idx / 6) % 6) * 20;
            let bi = (idx % 6) * 20;
            let _ = write!(self.scratch_buf, "#{idx};2;{ri};{gi};{bi}");
        }

        // 按 6 像素高的 Sixel 带单次遍历桶式编码（避免按色数重复扫描整条色带）
        let needed_masks = 216 * w;
        if self.band_masks_buf.len() < needed_masks {
            self.band_masks_buf.resize(needed_masks, 0);
        }
        for band_y in (0..h).step_by(6) {
            let band_h = (h - band_y).min(6);
            let mut band_used = [false; 216];
            for dy in 0..band_h {
                let bit = 1u8 << dy;
                let row = &self.indices_buf[(band_y + dy) * w..(band_y + dy + 1) * w];
                for (x, &c) in row.iter().enumerate() {
                    let ci = c as usize;
                    let base = ci * w;
                    if !band_used[ci] {
                        band_used[ci] = true;
                        self.band_masks_buf[base..base + w].fill(0);
                    }
                    self.band_masks_buf[base + x] |= bit;
                }
            }

            let mut first_in_band = true;
            for (c_idx, &present) in band_used.iter().enumerate() {
                if !present {
                    continue;
                }
                if !first_in_band {
                    self.scratch_buf.push('$');
                }
                first_in_band = false;
                let _ = write!(self.scratch_buf, "#{c_idx}");
                encode_rle_sixel_line(
                    &self.band_masks_buf[c_idx * w..(c_idx + 1) * w],
                    &mut self.scratch_buf,
                );
            }

            if band_y + 6 < h {
                self.scratch_buf.push('-');
            }
        }

        self.scratch_buf.push_str("\x1b\\");
        writer.write_all(self.scratch_buf.as_bytes())?;
        Ok(())
    }
}

fn encode_rle_sixel_line(masks: &[u8], out: &mut String) {
    let mut i = 0;
    while i < masks.len() {
        let m = masks[i];
        let mut run = 1usize;
        while i + run < masks.len() && masks[i + run] == m {
            run += 1;
        }
        let ch = (b'?' + m) as char;
        if run >= 4 {
            let _ = write!(out, "!{run}{ch}");
        } else {
            for _ in 0..run {
                out.push(ch);
            }
        }
        i += run;
    }
}

fn poll_da1_sixel(timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    let mut resp = Vec::with_capacity(64);
    let mut pfd = libc::pollfd {
        fd: 0,
        events: libc::POLLIN,
        revents: 0,
    };

    while Instant::now() < deadline {
        let rem_ms = deadline
            .saturating_duration_since(Instant::now())
            .as_millis()
            .clamp(1, 50) as i32;
        let ready = unsafe { libc::poll(&mut pfd, 1, rem_ms) };
        if ready <= 0 || (pfd.revents & libc::POLLIN) == 0 {
            continue;
        }
        let mut buf = [0u8; 64];
        let n = unsafe { libc::read(0, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
        if n <= 0 {
            break;
        }
        resp.extend_from_slice(&buf[..n as usize]);
        if let Some(parsed) = parse_da1_has_sixel(&resp) {
            return parsed;
        }
    }
    false
}

/// 解析 Primary DA 响应 `\x1b[?...c` 是否包含属性 `4` (Sixel)
pub fn parse_da1_has_sixel(resp: &[u8]) -> Option<bool> {
    let text = String::from_utf8_lossy(resp);
    let start = text.find("\x1b[?")?;
    let rest = &text[start + 3..];
    let end = rest.find('c')?;
    let attrs = &rest[..end];
    Some(attrs.split(';').any(|p| p.trim() == "4"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_da1_sixel_attribute() {
        assert_eq!(parse_da1_has_sixel(b"\x1b[?62;4;22c"), Some(true));
        assert_eq!(parse_da1_has_sixel(b"\x1b[?62;22;24c"), Some(false));
        assert_eq!(parse_da1_has_sixel(b"\x1b[?62;4"), None);
    }

    #[test]
    fn test_sixel_renders_valid_dcs_sequence() {
        let mut renderer = SixelRenderer::new();
        let data = vec![255u8; 8 * 6 * 3];
        let frame = RgbFrame {
            width: 8,
            height: 6,
            data,
            pts: 0.0,
        };
        let layout = Layout {
            render_cols: 4,
            render_rows: 2,
            pad_x: 0,
            pad_y: 0,
            term_w: 4,
            term_h: 2,
        };
        let mut out = Vec::new();
        renderer.render(&frame, &layout, &mut out).unwrap();
        let s = String::from_utf8(out).unwrap();
        assert!(s.starts_with("\x1b[1;1H\x1bPq\"1;1;8;6"));
        assert!(s.ends_with("\x1b\\"));
    }
}
