// 实时画面方向变换（0°/90°/180°/270° 旋转与水平/垂直镜像）
use crate::render::buffer::RgbFrame;
use clap::ValueEnum;

/// 支持的正交旋转角度
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Default)]
pub enum Rotation {
    #[default]
    #[value(name = "0")]
    Deg0,
    #[value(name = "90")]
    Deg90,
    #[value(name = "180")]
    Deg180,
    #[value(name = "270")]
    Deg270,
}

impl Rotation {
    pub fn degrees(self) -> u16 {
        match self {
            Self::Deg0 => 0,
            Self::Deg90 => 90,
            Self::Deg180 => 180,
            Self::Deg270 => 270,
        }
    }

    pub fn from_degrees(deg: i32) -> Self {
        match deg.rem_euclid(360) {
            90 => Self::Deg90,
            180 => Self::Deg180,
            270 => Self::Deg270,
            _ => Self::Deg0,
        }
    }

    pub fn rotate_by(self, delta_deg: i16) -> Self {
        Self::from_degrees(self.degrees() as i32 + delta_deg as i32)
    }

    /// 90° / 270° 旋转时是否需要交换宽高
    pub fn swaps_dimensions(self) -> bool {
        matches!(self, Self::Deg90 | Self::Deg270)
    }
}

/// 视频帧正交方向变换状态（旋转 + 水平/垂直镜像）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VideoTransform {
    pub rotation: Rotation,
    pub flip_h: bool,
    pub flip_v: bool,
}

impl VideoTransform {
    pub fn is_identity(self) -> bool {
        self.rotation == Rotation::Deg0 && !self.flip_h && !self.flip_v
    }

    /// 返回经过旋转后的逻辑显示宽高
    pub fn display_dimensions(self, src_w: u32, src_h: u32) -> (u32, u32) {
        if self.rotation.swaps_dimensions() {
            (src_h, src_w)
        } else {
            (src_w, src_h)
        }
    }

    /// 格式化用于诊断面板与提示的简短描述
    pub fn label(self, lang: crate::i18n::Lang) -> String {
        let i18n = crate::i18n::I18n(lang);
        if self.is_identity() {
            return "0°".to_string();
        }
        let mut parts = Vec::new();
        if self.rotation != Rotation::Deg0 {
            parts.push(format!("{}°", self.rotation.degrees()));
        }
        if self.flip_h {
            parts.push(i18n.tr("osd.flip_h_label").to_string());
        }
        if self.flip_v {
            parts.push(i18n.tr("osd.flip_v_label").to_string());
        }
        parts.join(" + ")
    }

    /// 对 RGB24 帧执行原地/重排变换；恒等变换时零开销直接返回
    pub fn apply(&self, frame: &mut RgbFrame, scratch: &mut Vec<u8>) {
        if self.is_identity() || frame.width == 0 || frame.height == 0 {
            return;
        }
        let w = frame.width as usize;
        let h = frame.height as usize;
        let expected_len = w * h * 3;
        if frame.data.len() < expected_len {
            return;
        }

        let (out_w, out_h) = if self.rotation.swaps_dimensions() {
            (h, w)
        } else {
            (w, h)
        };

        scratch.resize(out_w * out_h * 3, 0);
        let src = &frame.data;

        for y in 0..h {
            let sy = if self.flip_v { h - 1 - y } else { y };
            for x in 0..w {
                let sx = if self.flip_h { w - 1 - x } else { x };
                let (dx, dy) = match self.rotation {
                    Rotation::Deg0 => (sx, sy),
                    Rotation::Deg90 => (h - 1 - sy, sx),
                    Rotation::Deg180 => (w - 1 - sx, h - 1 - sy),
                    Rotation::Deg270 => (sy, w - 1 - sx),
                };
                let src_idx = (y * w + x) * 3;
                let dst_idx = (dy * out_w + dx) * 3;
                scratch[dst_idx..dst_idx + 3].copy_from_slice(&src[src_idx..src_idx + 3]);
            }
        }

        frame.width = out_w as u32;
        frame.height = out_h as u32;
        std::mem::swap(&mut frame.data, scratch);
    }
}

/// 画面填充模式（Contain 等比留黑边 / Cover 等比裁切铺满 / Stretch 拉伸铺满）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FitMode {
    #[default]
    Contain,
    Cover,
    Stretch,
}

impl FitMode {
    pub fn cycle(self) -> Self {
        match self {
            Self::Contain => Self::Cover,
            Self::Cover => Self::Stretch,
            Self::Stretch => Self::Contain,
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "contain" | "fit" => Some(Self::Contain),
            "cover" | "crop" | "fill" => Some(Self::Cover),
            "stretch" | "full" => Some(Self::Stretch),
            _ => None,
        }
    }

    pub fn label(self, lang: crate::i18n::Lang) -> &'static str {
        let i18n = crate::i18n::I18n(lang);
        match self {
            Self::Contain => i18n.tr("fit.contain"),
            Self::Cover => i18n.tr("fit.cover"),
            Self::Stretch => i18n.tr("fit.stretch"),
        }
    }
}

/// 局部缩放与平移状态（zoom 1.0~4.0，pan_x/pan_y 归一化 -1.0~1.0）
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ZoomPan {
    pub zoom: f64,
    pub pan_x: f64,
    pub pan_y: f64,
}

impl Default for ZoomPan {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
        }
    }
}

impl ZoomPan {
    pub fn is_identity(self) -> bool {
        (self.zoom - 1.0).abs() < 0.01 && self.pan_x.abs() < 1e-4 && self.pan_y.abs() < 1e-4
    }

    pub fn adjust_zoom(&mut self, delta: f64) {
        self.zoom = ((self.zoom + delta) * 100.0).round() / 100.0;
        self.zoom = self.zoom.clamp(1.0, 4.0);
        if (self.zoom - 1.0).abs() < 0.01 {
            self.zoom = 1.0;
            self.pan_x = 0.0;
            self.pan_y = 0.0;
        }
    }

    pub fn pan_by(&mut self, dx: f64, dy: f64) {
        self.pan_x = (self.pan_x + dx).clamp(-1.0, 1.0);
        self.pan_y = (self.pan_y + dy).clamp(-1.0, 1.0);
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// 根据填充模式、视口纵横比与局部缩放平移参数计算源帧裁剪矩形 `(x, y, w, h)`
pub fn compute_crop_rect(
    fw: u32,
    fh: u32,
    box_aspect: f64,
    fit_mode: FitMode,
    zoom_pan: ZoomPan,
) -> (u32, u32, u32, u32) {
    if fw < 2 || fh < 2 {
        return (0, 0, fw, fh);
    }
    let (base_w, base_h) = if fit_mode == FitMode::Cover && box_aspect > 0.05 {
        let frame_aspect = fw as f64 / fh as f64;
        if frame_aspect > box_aspect {
            let w = ((fh as f64 * box_aspect).round() as u32).clamp(2, fw);
            (w, fh)
        } else {
            let h = ((fw as f64 / box_aspect).round() as u32).clamp(2, fh);
            (fw, h)
        }
    } else {
        (fw, fh)
    };

    let zoom = zoom_pan.zoom.clamp(1.0, 4.0);
    let win_w = ((base_w as f64 / zoom).round() as u32).clamp(2, fw);
    let win_h = ((base_h as f64 / zoom).round() as u32).clamp(2, fh);

    let slack_x = fw.saturating_sub(win_w);
    let slack_y = fh.saturating_sub(win_h);
    let x0 = ((slack_x as f64) * 0.5 * (1.0 + zoom_pan.pan_x.clamp(-1.0, 1.0))).round() as u32;
    let y0 = ((slack_y as f64) * 0.5 * (1.0 + zoom_pan.pan_y.clamp(-1.0, 1.0))).round() as u32;

    (x0.min(slack_x), y0.min(slack_y), win_w, win_h)
}

/// 从 `frame` 裁剪出 `rect` 并缩放到 `(out_w, out_h)`；恒等时零开销返回
pub fn crop_and_scale_rgb(
    frame: &mut RgbFrame,
    rect: (u32, u32, u32, u32),
    out_w: u32,
    out_h: u32,
    scratch: &mut Vec<u8>,
) {
    let (rx, ry, rw, rh) = rect;
    let fw = frame.width;
    let fh = frame.height;
    if fw == 0 || fh == 0 || rw == 0 || rh == 0 || frame.data.len() < (fw * fh * 3) as usize {
        return;
    }
    let dst_w = if out_w >= 2 { out_w } else { rw };
    let dst_h = if out_h >= 2 { out_h } else { rh };
    if rx == 0 && ry == 0 && rw == fw && rh == fh && dst_w == fw && dst_h == fh {
        return;
    }

    scratch.resize((dst_w * dst_h * 3) as usize, 0);
    let src_stride = (fw * 3) as usize;

    if rw == dst_w && rh == dst_h {
        let row_bytes = (rw * 3) as usize;
        for y in 0..rh as usize {
            let src_off = (ry as usize + y) * src_stride + (rx as usize) * 3;
            let dst_off = y * row_bytes;
            scratch[dst_off..dst_off + row_bytes]
                .copy_from_slice(&frame.data[src_off..src_off + row_bytes]);
        }
    } else {
        scale_crop_bilinear_fixed(
            &frame.data,
            fw as usize,
            fh as usize,
            rect,
            dst_w as usize,
            dst_h as usize,
            scratch,
        );
    }

    frame.width = dst_w;
    frame.height = dst_h;
    std::mem::swap(&mut frame.data, scratch);
}

/// 使用预计算 X 轴映射与 Q8 定点数权重对裁剪矩形执行双线性缩放
fn scale_crop_bilinear_fixed(
    src: &[u8],
    fw: usize,
    fh: usize,
    rect: (u32, u32, u32, u32),
    dst_w: usize,
    dst_h: usize,
    dst: &mut [u8],
) {
    let (rx, ry, rw, rh) = (
        rect.0 as f32,
        rect.1 as f32,
        rect.2.max(1) as f32,
        rect.3.max(1) as f32,
    );
    let src_stride = fw * 3;
    let dst_stride = dst_w * 3;
    let sw_max = (rw - 1.0).max(0.0);
    let sh_max = (rh - 1.0).max(0.0);
    let dw = dst_w.max(1) as f32;
    let dh = dst_h.max(1) as f32;

    let x_map: Vec<(usize, usize, u32)> = (0..dst_w)
        .map(|dx| {
            let sx = rx + ((dx as f32 + 0.5) * rw / dw - 0.5).clamp(0.0, sw_max);
            let x0 = (sx.floor() as usize).min(fw - 1);
            let x1 = (x0 + 1).min(fw - 1);
            let fx = ((sx - x0 as f32) * 256.0).round().clamp(0.0, 256.0) as u32;
            (x0 * 3, x1 * 3, fx)
        })
        .collect();

    for dy in 0..dst_h {
        let sy = ry + ((dy as f32 + 0.5) * rh / dh - 0.5).clamp(0.0, sh_max);
        let y0 = (sy.floor() as usize).min(fh - 1);
        let y1 = (y0 + 1).min(fh - 1);
        let fy = ((sy - y0 as f32) * 256.0).round().clamp(0.0, 256.0) as u32;
        let wy0 = 256 - fy;

        let row0 = &src[y0 * src_stride..(y0 + 1) * src_stride];
        let row1 = &src[y1 * src_stride..(y1 + 1) * src_stride];
        let dst_row = &mut dst[dy * dst_stride..(dy + 1) * dst_stride];

        for (dx, &(x0_off, x1_off, fx)) in x_map.iter().enumerate() {
            let wx0 = 256 - fx;
            let d = dx * 3;
            for c in 0..3 {
                let top = row0[x0_off + c] as u32 * wx0 + row0[x1_off + c] as u32 * fx;
                let bot = row1[x0_off + c] as u32 * wx0 + row1[x1_off + c] as u32 * fx;
                dst_row[d + c] = ((top * wy0 + bot * fy + 32768) >> 16).min(255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_2x3() -> RgbFrame {
        // 宽=2, 高=3:
        // (0,0)=[1,0,0]  (1,0)=[2,0,0]
        // (0,1)=[3,0,0]  (1,1)=[4,0,0]
        // (0,2)=[5,0,0]  (1,2)=[6,0,0]
        RgbFrame {
            width: 2,
            height: 3,
            data: vec![
                1, 0, 0, 2, 0, 0, // row 0
                3, 0, 0, 4, 0, 0, // row 1
                5, 0, 0, 6, 0, 0, // row 2
            ],
            pts: 0.0,
        }
    }

    #[test]
    fn test_rotate_90_swaps_dimensions_and_pixels() {
        let mut frame = sample_2x3();
        let mut scratch = Vec::new();
        let tf = VideoTransform {
            rotation: Rotation::Deg90,
            flip_h: false,
            flip_v: false,
        };
        tf.apply(&mut frame, &mut scratch);
        assert_eq!((frame.width, frame.height), (3, 2));
        // 顺时针 90° 后第 0 行应为原左列从下到上: [5, 3, 1]
        assert_eq!(
            frame.data,
            vec![
                5, 0, 0, 3, 0, 0, 1, 0, 0, // row 0
                6, 0, 0, 4, 0, 0, 2, 0, 0, // row 1
            ]
        );
    }

    #[test]
    fn test_compute_crop_rect_cover_and_zoom_pan() {
        // 16:9 帧放进 1:1 视口：Cover 应居中裁出 100x100
        let r = compute_crop_rect(178, 100, 1.0, FitMode::Cover, ZoomPan::default());
        assert_eq!(r, (39, 0, 100, 100));

        // 2x 放大并向右下偏移 (pan = +1.0, +1.0)
        let zp = ZoomPan {
            zoom: 2.0,
            pan_x: 1.0,
            pan_y: 1.0,
        };
        let r2 = compute_crop_rect(200, 100, 2.0, FitMode::Contain, zp);
        assert_eq!(r2, (100, 50, 100, 50));
    }

    #[test]
    fn test_crop_and_scale_rgb_fixed_bilinear() {
        let mut frame = RgbFrame {
            width: 2,
            height: 2,
            data: vec![
                0, 100, 200, 100, 100, 200, // row 0
                0, 200, 200, 100, 200, 200, // row 1
            ],
            pts: 0.0,
        };
        let mut scratch = Vec::new();
        crop_and_scale_rgb(&mut frame, (0, 0, 2, 2), 4, 4, &mut scratch);
        assert_eq!((frame.width, frame.height), (4, 4));
        assert_eq!(frame.data.len(), 4 * 4 * 3);
        // 左上角与右下角应保持边界采样值，B 通道恒为 200
        assert_eq!(&frame.data[0..3], &[0, 100, 200]);
        assert_eq!(&frame.data[frame.data.len() - 3..], &[100, 200, 200]);
    }

    #[test]
    fn test_flip_h_and_v() {
        let mut frame = sample_2x3();
        let mut scratch = Vec::new();
        let tf = VideoTransform {
            rotation: Rotation::Deg0,
            flip_h: true,
            flip_v: true,
        };
        tf.apply(&mut frame, &mut scratch);
        assert_eq!((frame.width, frame.height), (2, 3));
        assert_eq!(
            frame.data,
            vec![
                6, 0, 0, 5, 0, 0, // row 0
                4, 0, 0, 3, 0, 0, // row 1
                2, 0, 0, 1, 0, 0, // row 2
            ]
        );
    }
}
