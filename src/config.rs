// 播放器配置与命令行参数解析模块
use crate::render::filter::ColorFilterPreset;
use crate::render::transform::{Rotation, VideoTransform};
use clap::{Parser, ValueEnum};
use std::path::PathBuf;

/// 支持的视频渲染后端模式
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Default)]
pub enum RenderMode {
    /// 自动根据终端类型挑选最佳模式（如 Ghostty/Kitty 优先 Kitty 协议，Foot 优先 Sixel，其余半块）
    #[default]
    Auto,
    /// Kitty 终端图形协议（针对 Ghostty/Kitty 等极速 GPU 原生画质）
    Kitty,
    /// Sixel 协议点阵渲染（带 DA1 能力探测，不支持时自动回退）
    Sixel,
    /// 24位真彩色 Unicode 六分块模式（2×3 实心字符，清晰度为 HalfBlock 的 3 倍）
    Sextant,
    /// 24位真彩色半块字符模式（▀，上下双像素，兼容性最高）
    HalfBlock,
    /// 24位真彩色盲文点阵模式（2×4 超清字符，分辨率为 HalfBlock 的 4 倍）
    Braille,
    /// 经典 ASCII 字符灰度梯度模式（黑客帝国复古风）
    Ascii,
}

/// 支持的硬件解码后端模式（运行时自动探测，不可用时自动回退 CPU 软解）
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Default)]
pub enum HwdecMode {
    /// 自动探测可用硬件加速（VA-API -> CUDA -> Vulkan），不可用则回退软解
    #[default]
    Auto,
    /// VA-API（Intel / AMD Linux 通用）
    Vaapi,
    /// CUDA / NVDEC（NVIDIA）
    Cuda,
    /// Vulkan Video
    Vulkan,
    /// 强制禁用硬解（纯 CPU 软解）
    No,
}

impl HwdecMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Vaapi => "vaapi",
            Self::Cuda => "cuda",
            Self::Vulkan => "vulkan",
            Self::No => "no",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "vaapi" => Some(Self::Vaapi),
            "cuda" | "nvdec" => Some(Self::Cuda),
            "vulkan" => Some(Self::Vulkan),
            "no" | "off" | "false" | "sw" => Some(Self::No),
            _ => None,
        }
    }

    pub fn display_name(self, lang: crate::i18n::Lang) -> &'static str {
        let i18n = crate::i18n::I18n(lang);
        match self {
            Self::Auto => i18n.tr("launcher.hwdec_auto"),
            Self::Vaapi => "VA-API (Intel/AMD)",
            Self::Cuda => "CUDA (NVIDIA)",
            Self::Vulkan => "Vulkan Video",
            Self::No => i18n.tr("launcher.hwdec_no"),
        }
    }

    pub fn cycle(self, forward: bool) -> Self {
        let order = [Self::Auto, Self::Vaapi, Self::Cuda, Self::Vulkan, Self::No];
        let pos = order.iter().position(|&m| m == self).unwrap_or(0);
        let next = if forward {
            (pos + 1) % order.len()
        } else if pos == 0 {
            order.len() - 1
        } else {
            pos - 1
        };
        order[next]
    }
}

/// CLI 循环策略覆盖项
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliLoopMode {
    Stop,
    Sequential,
    Playlist,
    Single,
}

/// vtplay 命令行参数定义
#[derive(Debug, Parser, Clone)]
#[command(name = "vtplay", version, about = "高性能多模式终端视频播放器", long_about = None)]
pub struct Config {
    /// 视频文件路径、目录或网络直链（支持多个；留空则进入交互式 TUI 启动器菜单）
    #[arg(value_name = "FILES")]
    pub files: Vec<PathBuf>,

    /// 指定起始播放时间（秒，用于断点续播）
    #[arg(long = "start", value_name = "SECONDS")]
    pub start: Option<f64>,

    /// 指定结束播放时间点（秒，到达后自动退出）
    #[arg(long = "end", value_name = "SECONDS")]
    pub end: Option<f64>,

    /// 指定最长播放时长（秒，从起播点起算，到达后自动退出）
    #[arg(long = "duration", value_name = "SECONDS")]
    pub duration: Option<f64>,

    /// 初始渲染模式 (auto, kitty, sixel, half-block, braille, ascii)；未显式指定时跟随 config.toml
    #[arg(short = 'm', long = "mode", value_enum)]
    pub render_mode: Option<RenderMode>,

    /// 初始色彩风格滤镜 (original, noir-bw, custom-hue；其余风格通过 ~/.config/vtplay/luts/*.cube 扩展)
    #[arg(short = 'f', long = "filter", value_enum, default_value_t = ColorFilterPreset::Original)]
    pub color_filter: ColorFilterPreset,

    /// 加载外部 .cube 3D LUT 调色文件
    #[arg(long = "lut", value_name = "FILE")]
    pub lut_file: Option<PathBuf>,

    /// 加载外部 .srt 字幕文件（未指定时自动匹配同目录同名字幕）
    #[arg(long = "sub", value_name = "FILE")]
    pub sub_file: Option<PathBuf>,

    /// 初始画面顺时针旋转角度 (0, 90, 180, 270)
    #[arg(long = "rotate", value_enum)]
    pub rotate: Option<Rotation>,

    /// 初始水平镜像翻转
    #[arg(long = "flip-h", default_value_t = false)]
    pub flip_h: bool,

    /// 初始垂直翻转
    #[arg(long = "flip-v", default_value_t = false)]
    pub flip_v: bool,

    /// 初始音量 (0.0 到 2.0)；未显式指定时跟随 config.toml
    #[arg(long = "volume")]
    pub volume: Option<f32>,

    /// 静音启动
    #[arg(long = "mute", default_value_t = false)]
    pub mute: bool,

    /// 循环播放（单文件为单曲循环，多文件/目录为列表循环）
    #[arg(short = 'l', long = "loop", default_value_t = false)]
    pub loop_playback: bool,

    /// 显式指定 CLI 循环模式 (stop, sequential, playlist, single)
    #[arg(long = "loop-mode", value_enum)]
    pub loop_mode: Option<CliLoopMode>,

    /// 传入单个本地视频时自动扫描同目录视频加入播放队列（CLI 默认关闭）
    #[arg(long = "scan-dir", default_value_t = false)]
    pub scan_dir: bool,

    /// 本次播放不写入播放历史记录
    #[arg(long = "no-history", default_value_t = false)]
    pub no_history: bool,

    /// 内部标记：是否由命令行直接传入播放目标（CLI 默认播完队列即退出）
    #[arg(skip)]
    pub cli_exit_on_finish: bool,

    /// 禁用音频输出
    #[arg(long = "no-audio", default_value_t = false)]
    pub no_audio: bool,

    /// 硬件解码后端 (auto, vaapi, cuda, vulkan, no)；未显式指定时跟随 config.toml
    #[arg(long = "hwdec", value_enum)]
    pub hwdec: Option<HwdecMode>,

    /// 强制禁用硬件加速（等价于 --hwdec=no）
    #[arg(long = "no-hwaccel", default_value_t = false)]
    pub no_hwaccel: bool,

    /// 内部标记：本次启动是否通过命令行显式指定了硬解参数（用于保证一次性覆盖不改写 config.toml）
    #[arg(skip)]
    pub cli_hwdec_override: bool,

    /// 网络流前向缓冲上限（MB，例如 128）；未指定时网络流默认跟随 config.toml，本地文件默认 24MB
    #[arg(long = "cache-mb", value_name = "MB")]
    pub cache_mb: Option<usize>,

    /// 渲染输出最大帧率上限 (0 表示不限制，随片源帧率；建议低配或 SSH 可设为 24 / 30)
    #[arg(long = "max-fps", value_name = "FPS")]
    pub max_fps: Option<u32>,

    /// 内部字段：从 config.toml 同步的默认网络前向缓存（MB）与回看缓存（MB）
    #[arg(skip)]
    pub default_net_cache_mb: Option<usize>,
    #[arg(skip)]
    pub default_back_cache_mb: Option<usize>,

    /// 启用调试日志（默认输出到 vtplay.log）
    #[arg(short = 'd', long = "debug", default_value_t = false)]
    pub debug: bool,

    /// 自定义日志文件输出路径
    #[arg(long = "log", value_name = "LOG_FILE")]
    pub log_file: Option<PathBuf>,

    /// 打印默认配置模板（config.toml）并退出
    #[arg(long = "dump-config", default_value_t = false)]
    pub dump_config: bool,
}

impl Config {
    pub fn has_cli_hwdec_override(&self) -> bool {
        self.no_hwaccel || self.hwdec.is_some()
    }

    pub fn effective_hwdec(&self) -> HwdecMode {
        if self.no_hwaccel {
            HwdecMode::No
        } else {
            self.hwdec.unwrap_or(HwdecMode::Auto)
        }
    }

    pub fn effective_render_mode(&self, default: RenderMode) -> RenderMode {
        self.render_mode.unwrap_or(default)
    }

    pub fn effective_volume(&self, default: f32) -> f32 {
        self.volume.unwrap_or(default).clamp(0.0, 2.0)
    }

    pub fn effective_max_fps(&self, default: u32) -> u32 {
        let fps = self.max_fps.unwrap_or(default);
        if fps == 0 { 0 } else { fps.clamp(10, 120) }
    }

    pub fn effective_transform(
        &self,
        default_rotation_deg: u16,
        default_flip_h: bool,
        default_flip_v: bool,
    ) -> VideoTransform {
        VideoTransform {
            rotation: self
                .rotate
                .unwrap_or_else(|| Rotation::from_degrees(default_rotation_deg as i32)),
            flip_h: self.flip_h || default_flip_h,
            flip_v: self.flip_v || default_flip_v,
        }
    }

    pub fn effective_forward_cache_bytes(&self, is_network: bool) -> usize {
        let mb = if let Some(cli_mb) = self.cache_mb {
            cli_mb.clamp(8, 2048)
        } else if is_network {
            self.default_net_cache_mb.unwrap_or(128).clamp(16, 2048)
        } else {
            24
        };
        mb * 1024 * 1024
    }

    pub fn effective_back_cache_bytes(&self, is_network: bool) -> usize {
        let mb = if is_network {
            self.default_back_cache_mb.unwrap_or(64).clamp(8, 512)
        } else {
            self.default_back_cache_mb.unwrap_or(16).clamp(8, 32)
        };
        mb * 1024 * 1024
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cli_explicit_defaults_distinguished_from_omitted() {
        let omitted = Config::try_parse_from(["vtplay", "a.mp4"]).unwrap();
        assert_eq!(omitted.render_mode, None);
        assert_eq!(omitted.volume, None);
        assert_eq!(omitted.hwdec, None);
        assert!(!omitted.has_cli_hwdec_override());
        assert_eq!(
            omitted.effective_render_mode(RenderMode::HalfBlock),
            RenderMode::HalfBlock
        );
        assert!((omitted.effective_volume(0.5) - 0.5).abs() < 1e-6);

        let explicit = Config::try_parse_from([
            "vtplay", "a.mp4", "--mode", "auto", "--volume", "1.0", "--hwdec", "auto",
        ])
        .unwrap();
        assert_eq!(explicit.render_mode, Some(RenderMode::Auto));
        assert_eq!(explicit.volume, Some(1.0));
        assert_eq!(explicit.hwdec, Some(HwdecMode::Auto));
        assert!(explicit.has_cli_hwdec_override());
        assert_eq!(
            explicit.effective_render_mode(RenderMode::HalfBlock),
            RenderMode::Auto
        );
        assert!((explicit.effective_volume(0.5) - 1.0).abs() < 1e-6);

        // 缓存大小配置：未指定时本地默认 24MB/16MB，网络默认跟随 config.toml
        assert_eq!(
            omitted.effective_forward_cache_bytes(false),
            24 * 1024 * 1024
        );
        assert_eq!(omitted.effective_back_cache_bytes(false), 16 * 1024 * 1024);
        assert_eq!(
            omitted.effective_forward_cache_bytes(true),
            128 * 1024 * 1024
        );
        let with_cache = Config::try_parse_from(["vtplay", "a.mp4", "--cache-mb", "256"]).unwrap();
        assert_eq!(
            with_cache.effective_forward_cache_bytes(true),
            256 * 1024 * 1024
        );
    }
}
