// 持久化用户设置（config.toml / 键位映射 / 自动连播 / 扫描同目录）与收藏夹管理模块
use crate::config::{HwdecMode, RenderMode};
use crate::error::Result;
use crate::i18n::LanguageMode;
use crate::tui::event::{KeyMap, format_action, parse_action, parse_key_combo};
use crate::tui::history::HistoryManager;
use crate::tui::pixel_osd::OsdPosition;
use std::fs;
use std::path::{Path, PathBuf};

/// 支持的视频文件扩展名
pub const VIDEO_EXTENSIONS: &[&str] = &[
    "mp4", "mkv", "avi", "mov", "webm", "flv", "wmv", "m4v", "ts", "mts", "m2ts", "rmvb", "mpg",
    "mpeg", "vob", "3gp",
];

/// 判断路径是否为支持的视频文件
pub fn is_video_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|ext| {
            let lower = ext.to_ascii_lowercase();
            VIDEO_EXTENSIONS.contains(&lower.as_str())
        })
        .unwrap_or(false)
}

/// 判断路径是否为支持的视频文件（仅视频，不包含纯音频）
pub fn is_media_file(path: &Path) -> bool {
    is_video_file(path)
}

/// 解析终端拖入 / Bracketed Paste 传入的一个或多个路径，分别提取视频与 `.srt` 外挂字幕路径
pub fn parse_dropped_paths(raw: &str) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let tokens = tokenize_shell_paths(raw);
    let mut media_paths = Vec::new();
    let mut subtitle_paths = Vec::new();
    for tok in tokens {
        let p = resolve_dropped_token(&tok);
        if p.is_dir() {
            media_paths.extend(scan_dir_videos(&p));
        } else if p.is_file() {
            if is_media_file(&p) {
                media_paths.push(p);
            } else if crate::subtitle::is_subtitle_file(&p) {
                subtitle_paths.push(p);
            }
        }
    }
    (media_paths, subtitle_paths)
}

/// 解析终端拖入 / Bracketed Paste 传入的一个或多个媒体路径（兼容引号、转义空格、file:// URI 与目录）
pub fn parse_dropped_media_paths(raw: &str) -> Vec<PathBuf> {
    parse_dropped_paths(raw).0
}

/// 解析用户手动输入或粘贴的单个路径（兼容引号、反斜杠转义、`file://` URI 与 `~/` 家目录展开）
pub fn parse_single_path_input(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let tokens = tokenize_shell_paths(trimmed);
    let tok = tokens.into_iter().next()?;
    Some(resolve_dropped_token(&tok))
}

fn resolve_dropped_token(tok: &str) -> PathBuf {
    let decoded = if let Some(uri_path) = tok.strip_prefix("file://") {
        percent_decode_utf8(uri_path)
    } else {
        tok.to_string()
    };
    if let Some(rest) = decoded.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(decoded)
}

fn tokenize_shell_paths(raw: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;

    for ch in raw.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && quote.is_none() {
            escaped = true;
            continue;
        }
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                current.push(ch);
            }
            continue;
        }
        match ch {
            '\'' | '"' => quote = Some(ch),
            '\r' | '\n' | '\t' | ' ' => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(ch),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn percent_decode_utf8(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            ) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 扫描指定目录下的全部视频文件（按文件名升序）
pub fn scan_dir_videos(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut videos: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && is_video_file(p))
        .collect();
    videos.sort_by(|a, b| {
        a.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase()
            .cmp(
                &b.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_lowercase(),
            )
    });
    videos
}

/// 获取配置根目录 (~/.config/vtplay)
pub fn config_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .map(|base| base.join("vtplay"))
}

/// 播放列表四态循环模式（独立于 A-B 片段循环）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LoopMode {
    /// 播完当前集暂停/停止
    StopAtEnd,
    /// 顺序连播至列表末尾停止
    #[default]
    Sequential,
    /// 列表循环（播完最后一集回到第一集）
    LoopPlaylist,
    /// 单曲循环（重复播放当前集）
    LoopSingle,
}

impl LoopMode {
    pub fn next(self) -> Self {
        match self {
            Self::StopAtEnd => Self::Sequential,
            Self::Sequential => Self::LoopPlaylist,
            Self::LoopPlaylist => Self::LoopSingle,
            Self::LoopSingle => Self::StopAtEnd,
        }
    }

    pub fn display_name(self, lang: crate::i18n::Lang) -> &'static str {
        let zh = lang == crate::i18n::Lang::ZhCn;
        match self {
            Self::StopAtEnd => {
                if zh { "播完停止" } else { "Stop at end" }
            }
            Self::Sequential => {
                if zh { "顺序连播" } else { "Sequential" }
            }
            Self::LoopPlaylist => {
                if zh { "列表循环" } else { "Loop playlist" }
            }
            Self::LoopSingle => {
                if zh { "单曲循环" } else { "Loop single" }
            }
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::StopAtEnd => "stop",
            Self::Sequential => "sequential",
            Self::LoopPlaylist => "playlist",
            Self::LoopSingle => "single",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "stop" | "off" | "none" => Some(Self::StopAtEnd),
            "sequential" | "seq" | "next" => Some(Self::Sequential),
            "playlist" | "list" | "all" => Some(Self::LoopPlaylist),
            "single" | "one" | "file" => Some(Self::LoopSingle),
            _ => None,
        }
    }
}

/// 可自定义文字与进度条配色主题（支持 #RRGGBB，未填项保留默认）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColorTheme {
    pub toast: String,
    pub progress: String,
    pub pause: String,
    pub ab_loop: String,
    pub speed: String,
    pub volume: String,
    pub filter: String,
    pub text: String,
}

impl Default for ColorTheme {
    fn default() -> Self {
        Self {
            toast: "#e6ebf5".to_string(),
            progress: "#89dceb".to_string(),
            pause: "#f9e2af".to_string(),
            ab_loop: "#a6e3a1".to_string(),
            speed: "#89dceb".to_string(),
            volume: "#fab387".to_string(),
            filter: "#fab387".to_string(),
            text: "#e6ebf5".to_string(),
        }
    }
}

impl ColorTheme {
    pub fn parse_hex_rgb(hex: &str) -> Option<[u8; 3]> {
        let s = hex.trim().strip_prefix('#')?;
        if s.len() != 6 {
            return None;
        }
        let r = u8::from_str_radix(&s[0..2], 16).ok()?;
        let g = u8::from_str_radix(&s[2..4], 16).ok()?;
        let b = u8::from_str_radix(&s[4..6], 16).ok()?;
        Some([r, g, b])
    }

    pub fn ansi_fg(hex: &str, fallback: &str) -> String {
        let [r, g, b] = Self::parse_hex_rgb(hex)
            .or_else(|| Self::parse_hex_rgb(fallback))
            .unwrap_or([230, 235, 245]);
        format!("\x1b[1;38;2;{r};{g};{b}m")
    }
}

/// 用户持久化偏好设置（存储于 ~/.config/vtplay/config.toml）
#[derive(Debug, Clone, PartialEq)]
pub struct AppSettings {
    /// 播放结束时是否自动连播列表下一集（兼容旧字段，与 loop_mode 联动）
    pub auto_next: bool,
    /// 四态播放列表循环模式
    pub loop_mode: LoopMode,
    /// 打开单个本地视频时是否自动扫描同目录视频加入当前列表
    pub auto_scan_dir: bool,
    /// 默认渲染模式
    pub default_render_mode: RenderMode,
    /// 硬件解码偏好 (auto / vaapi / cuda / vulkan / no)
    pub hwdec: HwdecMode,
    /// 网络流前向缓冲上限（MB，默认 128，范围 16 ~ 2048）
    pub cache_mb: usize,
    /// 视频回看缓存上限（MB，默认 64，范围 8 ~ 512；本地文件自动限制在 32MB 内）
    pub back_cache_mb: usize,
    /// 默认启动音量 (0.1 ~ 2.0)
    pub default_volume: f32,
    /// 默认倍速步进（按 [ / ] 时每次增减幅度，默认 0.10x）
    pub speed_step: f32,
    /// 自定义拧色滤镜初始色相中心位置（度，0.0 ~ 360.0，默认 355.0）
    pub custom_hue_deg: f32,
    /// 自定义拧色滤镜保留色相半宽幅度（度，5.0 ~ 90.0，默认 24.0）
    pub custom_hue_width: f32,
    /// 默认启动加载的外部 .cube LUT 文件名或路径（留空则按原画启动）
    pub default_lut: String,
    /// 默认画面顺时针旋转角度 (0 / 90 / 180 / 270)
    pub default_rotation: u16,
    /// 默认是否开启水平镜像
    pub default_flip_h: bool,
    /// 默认是否开启垂直翻转
    pub default_flip_v: bool,
    /// 切换下一集时是否自动重置画面旋转/镜像为默认方向
    pub reset_transform_on_next: bool,
    /// 渲染输出最大帧率上限 (0 表示不限制；10 ~ 120 可为低配机/SSH 降耗)
    pub max_fps: u32,
    /// OSD 像素字体路径或字体名（留空则使用系统默认，不扫描 mpv 目录）
    pub osd_font: String,
    /// OSD 像素字体大小（仅 Kitty 模式生效，默认 28.0）
    pub osd_font_size: f32,
    /// OSD 气泡位置（默认左上角 TopLeft）
    pub osd_position: OsdPosition,
    /// 是否在非暂停的普通操作时显示底部进度条（false 对齐 mpv osd-bar=no）
    pub osd_bar: bool,
    /// 跳转气泡是否同时显示视频百分比
    pub osd_seek_percent: bool,
    /// 外挂字幕像素字体路径或字体名（仅 Kitty 模式生效；留空则懒加载系统默认字体）
    pub sub_font: String,
    /// 外挂字幕像素字体大小（仅 Kitty 模式生效，默认 34.0）
    pub sub_font_size: f32,
    /// 启动播放时是否自动加载同目录匹配的外挂字幕
    pub sub_enabled: bool,
    /// 字幕延迟调节默认步进（秒，默认 0.10 即 100ms，可设为 0.05~2.0）
    pub sub_delay_step: f32,
    /// 界面语言模式（auto / zh-cn / en）
    pub language: LanguageMode,
    /// 可自定义文字/进度条配色
    pub colors: ColorTheme,
    /// 自定义按键映射（未覆盖项使用默认键位）
    pub keymap: KeyMap,
    /// 用户在 [keys] 段落中显式覆盖的原始条目（用于无损回写 config.toml）
    pub custom_key_overrides: Vec<(String, String)>,
    /// 解析配置文件时检测到的键位冲突或无效条目警告
    pub config_warnings: Vec<String>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            auto_next: true,
            loop_mode: LoopMode::Sequential,
            auto_scan_dir: true,
            default_render_mode: RenderMode::Auto,
            hwdec: HwdecMode::Auto,
            cache_mb: 128,
            back_cache_mb: 64,
            default_volume: 1.0,
            speed_step: 0.10,
            custom_hue_deg: 355.0,
            custom_hue_width: 24.0,
            default_lut: String::new(),
            default_rotation: 0,
            default_flip_h: false,
            default_flip_v: false,
            reset_transform_on_next: true,
            max_fps: 0,
            osd_font: String::new(),
            osd_font_size: 28.0,
            osd_position: OsdPosition::TopLeft,
            osd_bar: true,
            osd_seek_percent: true,
            sub_font: String::new(),
            sub_font_size: 34.0,
            sub_enabled: true,
            sub_delay_step: 0.10,
            language: LanguageMode::Auto,
            colors: ColorTheme::default(),
            keymap: KeyMap::default(),
            custom_key_overrides: Vec::new(),
            config_warnings: Vec::new(),
        }
    }
}

impl AppSettings {
    pub fn config_path() -> Option<PathBuf> {
        config_dir().map(|d| d.join("config.toml"))
    }

    fn legacy_json_path() -> Option<PathBuf> {
        config_dir().map(|d| d.join("settings.json"))
    }

    pub fn load() -> Self {
        if let Some(p) = Self::config_path() {
            if let Ok(content) = fs::read_to_string(&p) {
                return Self::parse_toml(&content);
            }
        }
        // 兼容旧版 settings.json 迁移
        if let Some(legacy) = Self::legacy_json_path() {
            if let Ok(content) = fs::read_to_string(&legacy) {
                return Self::parse_json(&content);
            }
        }
        Self::default()
    }

    pub fn save(&self) -> Result<()> {
        let Some(p) = Self::config_path() else {
            return Ok(());
        };
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(p, self.to_toml())?;
        Ok(())
    }

    pub fn to_toml(&self) -> String {
        let mode_str = match self.default_render_mode {
            RenderMode::Auto => "auto",
            RenderMode::Kitty => "kitty",
            RenderMode::Sixel => "sixel",
            RenderMode::Sextant => "sextant",
            RenderMode::HalfBlock => "half-block",
            RenderMode::Braille => "braille",
            RenderMode::Ascii => "ascii",
        };
        let mut out = String::new();
        out.push_str("# vtplay 配置文件 (~/.config/vtplay/config.toml)\n");
        out.push_str("# 修改后重启播放器即可生效；未列出的快捷键均保留内置默认值。\n\n");
        out.push_str("[general]\n");
        out.push_str(&format!("loop_mode = \"{}\"\n", self.loop_mode.as_str()));
        out.push_str(&format!("auto_next = {}\n", self.auto_next));
        out.push_str(&format!("auto_scan_dir = {}\n", self.auto_scan_dir));
        out.push_str(&format!("default_render_mode = \"{mode_str}\"\n"));
        out.push_str(&format!("hwdec = \"{}\"\n", self.hwdec.as_str()));
        out.push_str(&format!("cache_mb = {}\n", self.cache_mb));
        out.push_str(&format!("back_cache_mb = {}\n", self.back_cache_mb));
        out.push_str(&format!("default_volume = {:.2}\n", self.default_volume));
        out.push_str(&format!("speed_step = {:.2}\n", self.speed_step));
        out.push_str(&format!("custom_hue_deg = {:.1}\n", self.custom_hue_deg));
        out.push_str(&format!(
            "custom_hue_width = {:.1}\n",
            self.custom_hue_width
        ));
        out.push_str(&format!("default_lut = \"{}\"\n", self.default_lut));
        out.push_str(&format!("default_rotation = {}\n", self.default_rotation));
        out.push_str(&format!("default_flip_h = {}\n", self.default_flip_h));
        out.push_str(&format!("default_flip_v = {}\n", self.default_flip_v));
        out.push_str(&format!(
            "reset_transform_on_next = {}\n",
            self.reset_transform_on_next
        ));
        out.push_str(&format!("max_fps = {}\n\n", self.max_fps));
        out.push_str(&format!("language = \"{}\"\n", self.language.as_str()));

        out.push_str("[osd]\n");
        out.push_str(&format!("font = \"{}\"\n", self.osd_font));
        out.push_str(&format!("font_size = {:.1}\n", self.osd_font_size));
        out.push_str(&format!("position = \"{}\"\n", self.osd_position.as_str()));
        out.push_str(&format!("bar = {}\n", self.osd_bar));
        out.push_str(&format!("seek_percent = {}\n\n", self.osd_seek_percent));

        out.push_str("[subtitle]\n");
        out.push_str(&format!("font = \"{}\"\n", self.sub_font));
        out.push_str(&format!("font_size = {:.1}\n", self.sub_font_size));
        out.push_str(&format!("enabled = {}\n", self.sub_enabled));
        out.push_str(&format!("delay_step = {:.2}\n\n", self.sub_delay_step));

        out.push_str("[colors]\n");
        out.push_str(&format!("toast = \"{}\"\n", self.colors.toast));
        out.push_str(&format!("progress = \"{}\"\n", self.colors.progress));
        out.push_str(&format!("pause = \"{}\"\n", self.colors.pause));
        out.push_str(&format!("ab_loop = \"{}\"\n", self.colors.ab_loop));
        out.push_str(&format!("speed = \"{}\"\n", self.colors.speed));
        out.push_str(&format!("volume = \"{}\"\n", self.colors.volume));
        out.push_str(&format!("filter = \"{}\"\n", self.colors.filter));
        out.push_str(&format!("text = \"{}\"\n\n", self.colors.text));

        out.push_str("[keys]\n");
        out.push_str("# 按键自定义示例（支持参数化指令，如 \"seek +3\" / \"seek -10\" / \"volume +0.05\"）：\n");
        out.push_str("# \"right\" = \"seek +5\"\n");
        out.push_str("# \"left\" = \"seek -5\"\n");
        out.push_str("# \"up\" = \"seek +60\"\n");
        out.push_str("# \"down\" = \"seek -60\"\n");
        out.push_str("# \"l\" = \"ab-loop\"\n");
        out.push_str("# \"R\" = \"reset\"\n");
        out.push_str("# \"?\" = \"help\"\n");

        if self.custom_key_overrides.is_empty() {
            // 首次生成时把核心默认绑定以注释形式列出，方便用户直接对照修改
            for (combo, action) in &self.keymap.bindings {
                let k = combo.format_name();
                let a = format_action(*action);
                out.push_str(&format!("# \"{k}\" = \"{a}\"\n"));
            }
        } else {
            for (k, v) in &self.custom_key_overrides {
                out.push_str(&format!("\"{k}\" = \"{v}\"\n"));
            }
        }
        out
    }

    pub fn parse_toml(src: &str) -> Self {
        let mut settings = Self::default();
        let mut section = "";
        let mut seen_custom_keys = Vec::new();

        for raw_line in src.lines() {
            let line = strip_toml_comment(raw_line).trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                section = line[1..line.len() - 1].trim();
                continue;
            }
            let Some((raw_k, raw_v)) = line.split_once('=') else {
                continue;
            };
            let key = unquote_toml(raw_k.trim());
            let val = raw_v.trim();

            match section {
                "" | "general" => match key.as_str() {
                    "loop_mode" => {
                        if let Some(m) = LoopMode::from_str(&unquote_toml(val)) {
                            settings.loop_mode = m;
                            settings.auto_next = m != LoopMode::StopAtEnd;
                        }
                    }
                    "auto_next" => {
                        if let Some(b) = parse_bool_val(val) {
                            settings.auto_next = b;
                            if !b && settings.loop_mode == LoopMode::Sequential {
                                settings.loop_mode = LoopMode::StopAtEnd;
                            }
                        }
                    }
                    "auto_scan_dir" => {
                        if let Some(b) = parse_bool_val(val) {
                            settings.auto_scan_dir = b;
                        }
                    }
                    "default_render_mode" => {
                        let m = unquote_toml(val).to_ascii_lowercase();
                        settings.default_render_mode = match m.as_str() {
                            "kitty" => RenderMode::Kitty,
                            "sixel" => RenderMode::Sixel,
                            "sextant" => RenderMode::Sextant,
                            "half-block" | "halfblock" => RenderMode::HalfBlock,
                            "braille" => RenderMode::Braille,
                            "ascii" => RenderMode::Ascii,
                            _ => RenderMode::Auto,
                        };
                    }
                    "hwdec" => {
                        if let Some(h) = HwdecMode::from_str(&unquote_toml(val)) {
                            settings.hwdec = h;
                        }
                    }
                    "cache_mb" => {
                        if let Ok(v) = val.parse::<usize>() {
                            settings.cache_mb = v.clamp(16, 2048);
                        }
                    }
                    "back_cache_mb" => {
                        if let Ok(v) = val.parse::<usize>() {
                            settings.back_cache_mb = v.clamp(8, 512);
                        }
                    }
                    "default_volume" => {
                        if let Ok(v) = val.parse::<f32>() {
                            settings.default_volume = v.clamp(0.1, 2.0);
                        }
                    }
                    "speed_step" => {
                        if let Ok(v) = val.parse::<f32>() {
                            settings.speed_step = v.clamp(0.05, 1.0);
                        }
                    }
                    "custom_hue_deg" => {
                        if let Ok(v) = val.parse::<f32>() {
                            settings.custom_hue_deg = v.rem_euclid(360.0);
                        }
                    }
                    "custom_hue_width" => {
                        if let Ok(v) = val.parse::<f32>() {
                            settings.custom_hue_width = v.clamp(5.0, 90.0);
                        }
                    }
                    "default_lut" => {
                        settings.default_lut = unquote_toml(val);
                    }
                    "default_rotation" => {
                        if let Ok(v) = val.parse::<i32>() {
                            settings.default_rotation = match v.rem_euclid(360) {
                                90 => 90,
                                180 => 180,
                                270 => 270,
                                _ => 0,
                            };
                        }
                    }
                    "default_flip_h" => {
                        if let Some(b) = parse_bool_val(val) {
                            settings.default_flip_h = b;
                        }
                    }
                    "default_flip_v" => {
                        if let Some(b) = parse_bool_val(val) {
                            settings.default_flip_v = b;
                        }
                    }
                    "reset_transform_on_next" => {
                        if let Some(b) = parse_bool_val(val) {
                            settings.reset_transform_on_next = b;
                        }
                    }
                    "max_fps" => {
                        if let Ok(v) = val.parse::<u32>() {
                            settings.max_fps = if v == 0 { 0 } else { v.clamp(10, 120) };
                        }
                    }
                    "language" => {
                        if let Some(lm) = LanguageMode::from_str(&unquote_toml(val)) {
                            settings.language = lm;
                        }
                    }
                    "osd_font_size" => {
                        if let Ok(v) = val.parse::<f32>() {
                            settings.osd_font_size = v.clamp(14.0, 64.0);
                        }
                    }
                    "osd_bar" => {
                        if let Some(b) = parse_bool_val(val) {
                            settings.osd_bar = b;
                        }
                    }
                    _ => {}
                },
                "osd" => match key.as_str() {
                    "font" => {
                        settings.osd_font = unquote_toml(val);
                    }
                    "font_size" => {
                        if let Ok(v) = val.parse::<f32>() {
                            settings.osd_font_size = v.clamp(14.0, 64.0);
                        }
                    }
                    "position" => {
                        if let Some(p) = OsdPosition::from_str(&unquote_toml(val)) {
                            settings.osd_position = p;
                        }
                    }
                    "bar" => {
                        if let Some(b) = parse_bool_val(val) {
                            settings.osd_bar = b;
                        }
                    }
                    "seek_percent" => {
                        if let Some(b) = parse_bool_val(val) {
                            settings.osd_seek_percent = b;
                        }
                    }
                    _ => {}
                },
                "subtitle" => match key.as_str() {
                    "font" => {
                        settings.sub_font = unquote_toml(val);
                    }
                    "font_size" => {
                        if let Ok(v) = val.parse::<f32>() {
                            settings.sub_font_size = v.clamp(16.0, 72.0);
                        }
                    }
                    "enabled" => {
                        if let Some(b) = parse_bool_val(val) {
                            settings.sub_enabled = b;
                        }
                    }
                    "delay_step" => {
                        if let Ok(v) = val.parse::<f32>() {
                            settings.sub_delay_step = v.clamp(0.05, 2.0);
                        }
                    }
                    _ => {}
                },
                "colors" => {
                    let hex = unquote_toml(val);
                    if ColorTheme::parse_hex_rgb(&hex).is_some() {
                        match key.as_str() {
                            "toast" => settings.colors.toast = hex,
                            "progress" => settings.colors.progress = hex,
                            "pause" => settings.colors.pause = hex,
                            "ab_loop" => settings.colors.ab_loop = hex,
                            "speed" => settings.colors.speed = hex,
                            "volume" => settings.colors.volume = hex,
                            "filter" => settings.colors.filter = hex,
                            "text" => settings.colors.text = hex,
                            _ => {}
                        }
                    }
                }
                "keys" => {
                    let act_str = unquote_toml(val);
                    match (parse_key_combo(&key), parse_action(&act_str)) {
                        (Some(combo), Some(action)) => {
                            if seen_custom_keys.contains(&combo) {
                                let warn = format!(
                                    "键位冲突: \"{key}\" 在 [keys] 中被重复绑定，仅最后一条生效"
                                );
                                log::warn!("{warn}");
                                settings.config_warnings.push(warn);
                            } else {
                                seen_custom_keys.push(combo);
                            }
                            settings.keymap.set_binding(combo, action);
                            settings.custom_key_overrides.push((key, act_str));
                        }
                        _ => {
                            let warn = format!("无效键位配置已忽略: \"{key}\" = \"{act_str}\"");
                            log::warn!("{warn}");
                            settings.config_warnings.push(warn);
                        }
                    }
                }
                _ => {}
            }
        }

        let core_warns = settings.keymap.check_core_bindings();
        for w in core_warns {
            log::warn!("{w}");
            settings.config_warnings.push(w);
        }

        settings
    }

    fn parse_json(src: &str) -> Self {
        let mut settings = Self::default();
        if let Some(v) = extract_bool_field(src, "auto_next") {
            settings.auto_next = v;
            settings.loop_mode = if v {
                LoopMode::Sequential
            } else {
                LoopMode::StopAtEnd
            };
        }
        if let Some(v) = extract_bool_field(src, "auto_scan_dir") {
            settings.auto_scan_dir = v;
        }
        settings
    }
}

/// 单条收藏夹记录
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FavoriteItem {
    pub url_or_path: String,
    pub title: String,
}

/// 收藏夹持久化管理器 (~/.config/vtplay/favorites.json)
pub struct FavoritesManager;

impl FavoritesManager {
    fn path() -> Option<PathBuf> {
        config_dir().map(|d| d.join("favorites.json"))
    }

    pub fn load() -> Vec<FavoriteItem> {
        let Some(p) = Self::path() else {
            return Vec::new();
        };
        let Ok(content) = fs::read_to_string(p) else {
            return Vec::new();
        };
        Self::parse_json(&content)
    }

    pub fn save(items: &[FavoriteItem]) -> Result<()> {
        let Some(p) = Self::path() else {
            return Ok(());
        };
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = String::from("[\n");
        for (i, item) in items.iter().enumerate() {
            out.push_str("  {\n");
            out.push_str(&format!(
                "    \"url_or_path\": \"{}\",\n",
                escape_json(&item.url_or_path)
            ));
            out.push_str(&format!(
                "    \"title\": \"{}\"\n",
                escape_json(&item.title)
            ));
            if i + 1 < items.len() {
                out.push_str("  },\n");
            } else {
                out.push_str("  }\n");
            }
        }
        out.push_str("]\n");
        fs::write(p, out)?;
        Ok(())
    }

    /// 切换指定视频的收藏状态（已收藏则移除，未收藏则置顶添加），返回切换后是否处于收藏态
    pub fn toggle(url_or_path: &str, title_opt: Option<&str>) -> bool {
        let mut items = Self::load();
        if let Some(pos) = items.iter().position(|x| x.url_or_path == url_or_path) {
            items.remove(pos);
            let _ = Self::save(&items);
            false
        } else {
            let title = title_opt
                .map(|s| s.to_string())
                .unwrap_or_else(|| HistoryManager::derive_title(url_or_path));
            items.insert(
                0,
                FavoriteItem {
                    url_or_path: url_or_path.to_string(),
                    title,
                },
            );
            let _ = Self::save(&items);
            true
        }
    }

    pub fn remove(url_or_path: &str) {
        let mut items = Self::load();
        items.retain(|x| x.url_or_path != url_or_path);
        let _ = Self::save(&items);
    }

    #[allow(dead_code)]
    pub fn is_favorite(url_or_path: &str) -> bool {
        Self::load().iter().any(|x| x.url_or_path == url_or_path)
    }

    fn parse_json(src: &str) -> Vec<FavoriteItem> {
        let mut items = Vec::new();
        let mut pos = 0;
        while let Some(obj_start) = src[pos..].find('{') {
            let start = pos + obj_start;
            let Some(obj_end) = src[start..].find('}') else {
                break;
            };
            let block = &src[start..=start + obj_end];
            if let Some(url) = extract_str_field(block, "url_or_path") {
                let title = extract_str_field(block, "title")
                    .unwrap_or_else(|| HistoryManager::derive_title(&url));
                items.push(FavoriteItem {
                    url_or_path: url,
                    title,
                });
            }
            pos = start + obj_end + 1;
        }
        items
    }
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_quotes = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' && in_quotes {
            escaped = true;
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
        } else if ch == '#' && !in_quotes {
            return &line[..idx];
        }
    }
    line
}

fn unquote_toml(s: &str) -> String {
    let t = s.trim();
    if t.len() >= 2
        && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\'')))
    {
        t[1..t.len() - 1].to_string()
    } else {
        t.to_string()
    }
}

fn parse_bool_val(s: &str) -> Option<bool> {
    match s.trim() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn extract_bool_field(src: &str, key: &str) -> Option<bool> {
    let pat = format!("\"{key}\"");
    let kpos = src.find(&pat)?;
    let colon = src[kpos + pat.len()..].find(':')?;
    let rest = src[kpos + pat.len() + colon + 1..].trim_start();
    if rest.starts_with("true") {
        Some(true)
    } else if rest.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

fn extract_str_field(block: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\"");
    let kpos = block.find(&pat)?;
    let colon = block[kpos + pat.len()..].find(':')?;
    let after = block[kpos + pat.len() + colon + 1..].trim_start();
    if !after.starts_with('"') {
        return None;
    }
    let mut out = String::new();
    let mut chars = after[1..].chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some(o) => out.push(o),
                None => break,
            }
        } else if c == '"' {
            return Some(out);
        } else {
            out.push(c);
        }
    }
    None
}

fn escape_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_settings_json_roundtrip() {
        let src = "{\n  \"auto_next\": false,\n  \"auto_scan_dir\": true\n}\n";
        let parsed = AppSettings::parse_json(src);
        assert!(!parsed.auto_next);
        assert!(parsed.auto_scan_dir);
    }

    #[test]
    fn test_settings_toml_roundtrip_and_custom_keys() {
        let src = r#"
[general]
auto_next = false
auto_scan_dir = true
default_render_mode = "braille"
default_volume = 0.80
speed_step = 0.25

[keys]
"right" = "seek +3"
"d" = "seek +10"
"d" = "speed +0.1"
"2" = "speed =2.0"
"#;
        let parsed = AppSettings::parse_toml(src);
        assert!(!parsed.auto_next);
        assert!(parsed.auto_scan_dir);
        assert_eq!(parsed.default_render_mode, RenderMode::Braille);
        assert!((parsed.default_volume - 0.80).abs() < 1e-4);
        assert!((parsed.speed_step - 0.25).abs() < 1e-4);
        assert!(
            parsed
                .config_warnings
                .iter()
                .any(|w| w.contains("键位冲突"))
        );
        assert_eq!(
            parsed.keymap.resolve(crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Right,
                crossterm::event::KeyModifiers::NONE
            )),
            crate::tui::event::PlayerAction::Seek(3)
        );
        assert_eq!(
            parsed.keymap.resolve(crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Char('d'),
                crossterm::event::KeyModifiers::NONE
            )),
            crate::tui::event::PlayerAction::AdjustSpeed(0.1)
        );
        assert_eq!(
            parsed.keymap.resolve(crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Char('2'),
                crossterm::event::KeyModifiers::NONE
            )),
            crate::tui::event::PlayerAction::SetSpeed(2.0)
        );
    }

    #[test]
    fn test_favorites_json_roundtrip() {
        let items = vec![FavoriteItem {
            url_or_path: "/tmp/a \"b\".mp4".into(),
            title: "a \"b\".mp4".into(),
        }];
        let mut out = String::from("[\n  {\n");
        out.push_str(&format!(
            "    \"url_or_path\": \"{}\",\n",
            escape_json(&items[0].url_or_path)
        ));
        out.push_str(&format!(
            "    \"title\": \"{}\"\n",
            escape_json(&items[0].title)
        ));
        out.push_str("  }\n]\n");
        let parsed = FavoritesManager::parse_json(&out);
        assert_eq!(parsed, items);
    }

    #[test]
    fn test_parse_dropped_media_paths_handles_temp_files_and_uris() {
        let dir = std::env::temp_dir().join("vtplay_drop_test");
        let _ = fs::create_dir_all(&dir);
        let f1 = dir.join("clip one.mp4");
        let f2 = dir.join("clip2.mkv");
        let _ = fs::write(&f1, b"");
        let _ = fs::write(&f2, b"");

        let raw = format!(
            "'{}' file://{}",
            f1.display(),
            f2.to_string_lossy().replace(' ', "%20")
        );
        let parsed = parse_dropped_media_paths(&raw);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0], f1);
        assert_eq!(parsed[1], f2);

        let _ = fs::remove_dir_all(&dir);
    }
}
