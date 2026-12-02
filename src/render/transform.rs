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
    #[allow(dead_code)]
    pub fn label(self) -> String {
        self.label_for(crate::i18n::Lang::ZhCn)
    }

    pub fn label_for(self, lang: crate::i18n::Lang) -> String {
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
