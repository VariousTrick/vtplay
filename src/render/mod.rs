// 渲染系统核心门面与抽象 Trait
pub mod ascii;
pub mod braille;
pub mod buffer;
pub mod filter;
pub mod halfblock;
pub mod kitty;
pub mod sextant;
pub mod sixel;
pub mod transform;

use crate::config::RenderMode;
use crate::error::Result;
use crate::render::ascii::AsciiRenderer;
use crate::render::braille::BrailleRenderer;
use crate::render::buffer::RgbFrame;
use crate::render::filter::{ColorFilter, ColorFilterPreset};
use crate::render::halfblock::HalfBlockRenderer;
use crate::render::kitty::KittyRenderer;
use crate::render::sextant::SextantRenderer;
use crate::render::sixel::SixelRenderer;
use crate::render::transform::{
    FitMode, Rotation, VideoTransform, ZoomPan, compute_crop_rect, crop_and_scale_rgb,
};
use std::io::Write;

/// 屏幕布局与居中排版参数
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    pub render_cols: u16,
    pub render_rows: u16,
    pub pad_x: u16,
    pub pad_y: u16,
    pub term_w: u16,
    pub term_h: u16,
}

/// 综合渲染调度器
pub struct RenderEngine {
    current_mode: RenderMode,
    halfblock: HalfBlockRenderer,
    sextant: SextantRenderer,
    braille: BrailleRenderer,
    ascii: AsciiRenderer,
    kitty: KittyRenderer,
    sixel: SixelRenderer,
    filter: ColorFilter,
    transform: VideoTransform,
    transform_scratch: Vec<u8>,
    fit_mode: FitMode,
    zoom_pan: ZoomPan,
    viewport_crop: Option<(f64, u32, u32)>,
    kitty_shm_probed: bool,
    sixel_probed: bool,
}

impl RenderEngine {
    /// 初始化渲染引擎，支持自动探测终端环境与初始色彩风格及自定义拧色参数
    pub fn new(
        preferred: RenderMode,
        filter_preset: ColorFilterPreset,
        custom_hue_deg: f32,
        custom_hue_width: f32,
    ) -> Self {
        let active_mode = match preferred {
            RenderMode::Auto => Self::detect_best_mode(),
            specific => specific,
        };

        Self {
            current_mode: active_mode,
            halfblock: HalfBlockRenderer::new(),
            sextant: SextantRenderer::new(),
            braille: BrailleRenderer::new(),
            ascii: AsciiRenderer::new(),
            kitty: KittyRenderer::new(),
            sixel: SixelRenderer::new(),
            filter: ColorFilter::with_hue_config(filter_preset, custom_hue_deg, custom_hue_width),
            transform: VideoTransform::default(),
            transform_scratch: Vec::new(),
            fit_mode: FitMode::Contain,
            zoom_pan: ZoomPan::default(),
            viewport_crop: None,
            kitty_shm_probed: false,
            sixel_probed: false,
        }
    }

    /// 检查终端是否支持 Kitty 图形协议
    pub fn supports_kitty() -> bool {
        // VSCode 内置终端目前对 Kitty 协议支持不完整
        if std::env::var("TERM_PROGRAM").map_or(false, |p| p == "vscode") {
            return false;
        }

        std::env::var("GHOSTTY_RESOURCES_DIR").is_ok()
            || std::env::var("KITTY_WINDOW_ID").is_ok()
            || std::env::var("WEZTERM_PANE").is_ok()
            || std::env::var("TERM_PROGRAM")
                .map_or(false, |p| p.contains("ghostty") || p == "WezTerm")
            || std::env::var("TERM").map_or(false, |t| {
                t.contains("kitty") || t.contains("ghostty") || t.contains("wezterm")
            })
    }

    /// 探测终端最佳图形能力
    fn detect_best_mode() -> RenderMode {
        if Self::supports_kitty() {
            return RenderMode::Kitty;
        }

        RenderMode::HalfBlock
    }

    /// 智能轮换下一渲染模式（按需懒探测尚未测过的 Kitty / Sixel 协议，不支持则自动跳过）
    pub fn cycle_mode<W: Write>(&mut self, writer: &mut W) -> RenderMode {
        let cur = self.current_mode;
        let mut next_after_kitty = || {
            if !self.sixel_probed {
                self.probe_sixel(writer);
            }
            if self.sixel.is_supported() {
                RenderMode::Sixel
            } else {
                RenderMode::Sextant
            }
        };

        self.current_mode = match cur {
            RenderMode::Kitty => next_after_kitty(),
            RenderMode::Sixel => RenderMode::Sextant,
            RenderMode::Sextant => RenderMode::HalfBlock,
            RenderMode::HalfBlock => RenderMode::Braille,
            RenderMode::Braille => RenderMode::Ascii,
            RenderMode::Ascii => {
                if Self::supports_kitty() {
                    RenderMode::Kitty
                } else {
                    next_after_kitty()
                }
            }
            _ => {
                if Self::supports_kitty() {
                    RenderMode::Kitty
                } else {
                    next_after_kitty()
                }
            }
        };

        if self.current_mode == RenderMode::Kitty && !self.kitty_shm_probed {
            self.probe_kitty_shm(writer);
        }

        self.current_mode
    }

    /// 按需探测 Sixel 协议支持情况 (DA1 属性 4)，结果缓存避免重复探测
    pub fn probe_sixel<W: Write>(&mut self, writer: &mut W) -> bool {
        if !self.sixel_probed {
            self.sixel.probe_sixel_support(writer);
            self.sixel_probed = true;
        }
        self.sixel.is_supported()
    }

    #[allow(dead_code)]
    pub fn is_sixel_enabled(&self) -> bool {
        self.sixel.is_supported()
    }

    pub fn set_mode(&mut self, mode: RenderMode) {
        self.current_mode = mode;
    }

    /// 获取当前模式
    pub fn current_mode(&self) -> RenderMode {
        self.current_mode
    }

    /// 按需探测 Kitty POSIX 共享内存 (t=s) 支持情况，结果缓存避免重复探测
    pub fn probe_kitty_shm<W: Write>(&mut self, writer: &mut W) -> bool {
        if !self.kitty_shm_probed {
            self.kitty.probe_shm_support(writer);
            self.kitty_shm_probed = true;
        }
        self.kitty.is_shm_enabled()
    }

    /// 查询 Kitty 渲染器当前是否启用了共享内存传输 (t=s)
    pub fn is_kitty_shm_enabled(&self) -> bool {
        self.kitty.is_shm_enabled()
    }

    pub fn set_filter_lang(&mut self, lang: crate::i18n::Lang) {
        self.filter.set_lang(lang);
    }

    /// 循环切换 3D LUT 色彩风格滤镜（含 ~/.config/vtplay/luts/ 下的外部 .cube）
    pub fn cycle_filter(&mut self) -> (String, Option<u16>, bool) {
        self.filter.cycle_preset()
    }

    /// 实时微调自定义保留色相中心（度）
    pub fn adjust_filter_hue(&mut self, delta_deg: f32) -> (String, u16) {
        self.filter.adjust_hue(delta_deg)
    }

    /// 加载指定路径的外部 .cube 3D LUT 文件
    pub fn load_filter_lut(
        &mut self,
        path: &std::path::Path,
    ) -> std::result::Result<String, String> {
        self.filter.load_external_file(path)
    }

    /// 获取当前生效的滤镜名称（原画时为 None）
    pub fn active_filter_label(&self) -> Option<String> {
        self.filter.active_label()
    }

    /// 获取 LUT 菜单项列表与当前激活索引
    pub fn lut_list_items(&self) -> (Vec<String>, usize) {
        self.filter.list_items()
    }

    /// 按索引选择滤镜或懒加载外部 .cube LUT
    pub fn select_filter_index(
        &mut self,
        idx: usize,
    ) -> std::result::Result<(String, Option<u16>, bool), String> {
        self.filter.select_index(idx)
    }

    /// 重置色彩滤镜为原画
    pub fn reset_filter(&mut self) {
        self.filter.reset();
    }

    pub fn transform(&self) -> VideoTransform {
        self.transform
    }

    pub fn set_transform(&mut self, transform: VideoTransform) {
        self.transform = transform;
    }

    pub fn rotate_by(&mut self, delta_deg: i16) -> VideoTransform {
        if delta_deg == 0 {
            self.transform.rotation = Rotation::Deg0;
        } else {
            self.transform.rotation = self.transform.rotation.rotate_by(delta_deg);
        }
        self.transform
    }

    pub fn toggle_flip_h(&mut self) -> VideoTransform {
        self.transform.flip_h = !self.transform.flip_h;
        self.transform
    }

    pub fn toggle_flip_v(&mut self) -> VideoTransform {
        self.transform.flip_v = !self.transform.flip_v;
        self.transform
    }

    pub fn fit_mode(&self) -> FitMode {
        self.fit_mode
    }

    pub fn set_fit_mode(&mut self, mode: FitMode) {
        self.fit_mode = mode;
    }

    pub fn cycle_fit_mode(&mut self) -> FitMode {
        self.fit_mode = self.fit_mode.cycle();
        self.fit_mode
    }

    pub fn zoom_pan(&self) -> ZoomPan {
        self.zoom_pan
    }

    pub fn zoom_pan_mut(&mut self) -> &mut ZoomPan {
        &mut self.zoom_pan
    }

    pub fn set_viewport_output(&mut self, box_aspect: f64, out_w: u32, out_h: u32) {
        self.viewport_crop = Some((box_aspect, out_w, out_h));
    }

    /// 渲染当前帧到终端（先执行方向变换与填充/局部裁剪，再执行 3D LUT 色彩风格化，最后结合 Layout 居中输出）
    pub fn render_frame<W: Write>(
        &mut self,
        frame: &mut RgbFrame,
        layout: &Layout,
        writer: &mut W,
    ) -> Result<()> {
        self.transform.apply(frame, &mut self.transform_scratch);
        if self.fit_mode == FitMode::Cover || !self.zoom_pan.is_identity() {
            if let Some((box_aspect, out_w, out_h)) = self.viewport_crop {
                let rect = compute_crop_rect(
                    frame.width,
                    frame.height,
                    box_aspect,
                    self.fit_mode,
                    self.zoom_pan,
                );
                let (dst_w, dst_h) = if self.current_mode == RenderMode::Kitty
                    && out_w >= rect.2
                    && out_h >= rect.3
                {
                    // Kitty 由终端按 c/r 网格缩放显示；纯放大时直接输出源裁剪尺寸，省去 CPU 插值与多余 SHM 传输
                    (rect.2, rect.3)
                } else {
                    (out_w, out_h)
                };
                crop_and_scale_rgb(frame, rect, dst_w, dst_h, &mut self.transform_scratch);
            }
        }
        self.filter.apply_in_place(&mut frame.data);
        match self.current_mode {
            RenderMode::Kitty => self.kitty.render(frame, layout, writer),
            RenderMode::Sixel => {
                if self.sixel.is_supported() {
                    self.sixel.render(frame, layout, writer)
                } else {
                    self.halfblock.render(frame, layout, writer)
                }
            }
            RenderMode::Sextant => self.sextant.render(frame, layout, writer),
            RenderMode::HalfBlock => self.halfblock.render(frame, layout, writer),
            RenderMode::Braille => self.braille.render(frame, layout, writer),
            RenderMode::Ascii => self.ascii.render(frame, layout, writer),
            _ => self.halfblock.render(frame, layout, writer),
        }
    }
}
