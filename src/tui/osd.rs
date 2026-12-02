// 屏幕状态显示（OSD, On-Screen Display）极简现代单行渲染组件
// 采用原生 MPV 极简克制单行风格（对齐 mpv --vo=tct / 纯终端模式）：
// 平时 100% 纯净无干扰，按键即时单行反馈，关闭/超时彻底擦除，绝不留多行残影
use crate::config::RenderMode;
use crate::i18n::{I18n, Lang};
use crate::tui::pixel_osd::{OsdPosition, PixelFontRenderer};
use crate::tui::settings::ColorTheme;
use crate::tui::text_width::{char_width, pad_to_width, str_width, truncate_to_width};
use std::fmt::Write as FmtWrite;
use std::time::{Duration, Instant};

const KITTY_TOAST_ID: u32 = 9002;

// 极简深色背景与 TrueColor 调色盘 (Catppuccin / Tokyo Night 配色体系)
pub const C_RESET: &str = "\x1b[0m";
pub const C_BAR_BG: &str = "\x1b[48;2;18;20;26m"; // 统一下底栏深色背景 (#12141a)
pub const C_BADGE_BG: &str = "\x1b[48;2;32;36;48m"; // 徽章微高亮背景 (#202430)
pub const C_BORDER: &str = "\x1b[38;2;69;71;90m"; // 弹窗边框灰 (#45475a)

// 文字与高亮
pub const C_TEXT_MAIN: &str = "\x1b[1;38;2;230;235;245m"; // 高亮纯白主文字 (#e6ebf5)
pub const C_TEXT_MUTED: &str = "\x1b[38;2;140;145;165m"; // 优雅中灰副文字 (#8c91a5)
pub const C_TEXT_DIM: &str = "\x1b[38;2;85;90;110m"; // 暗灰分割与未激活轨道 (#555a6e)

// 功能主题色
pub const C_CYAN: &str = "\x1b[1;38;2;137;220;235m"; // 冰青 (vtplay 标志 / 播放进度)
pub const C_GREEN: &str = "\x1b[1;38;2;166;227;161m"; // 薄荷绿 (高帧率 / 恢复 / 音量正常)
pub const C_YELLOW: &str = "\x1b[1;38;2;249;226;175m"; // 暖金 (暂停指示)
pub const C_RED: &str = "\x1b[1;38;2;243;139;168m"; // 柔粉红 (静音 / 丢帧 / 快退)
pub const C_PURPLE: &str = "\x1b[1;38;2;180;190;254m"; // 薰衣草紫 (渲染引擎)

pub const C_DOT: &str = "\x1b[1;38;2;255;255;255m"; // 进度条白色圆点游标
pub const C_BUFFERED: &str = "\x1b[38;2;90;140;175m"; // 次级中亮蓝灰，已缓冲区间 (#5a8caf)

/// 瞬态浮层动作类型
#[derive(Debug, Clone, PartialEq)]
pub enum OsdPopupKind {
    Seek { delta_secs: i64 },
    Volume { delta: f32 },
    Mute { muted: bool },
    Resume,
    Mode(RenderMode),
    Filter { label: String, hue_deg: Option<u16> },
    AbLoop { a: Option<f64>, b: Option<f64> },
    Speed(f64),
    Notice(String),
}

/// 瞬态浮层结构体（支持生命周期定时器与自动淡化）
#[derive(Debug, Clone)]
pub struct OsdPopup {
    pub kind: OsdPopupKind,
    pub created_at: Instant,
    pub duration: Duration,
}

impl OsdPopup {
    pub fn new(kind: OsdPopupKind, duration: Duration) -> Self {
        Self {
            kind,
            created_at: Instant::now(),
            duration,
        }
    }

    pub fn is_expired(&self) -> bool {
        self.created_at.elapsed() >= self.duration
    }
}

/// OSD 核心状态机与调度中心
#[derive(Debug, Clone)]
pub struct OsdState {
    pub paused: bool,
    pub current_secs: f64,
    pub total_secs: f64,
    pub volume: f32,
    pub muted: bool,
    pub mode: RenderMode,
    pub kitty_shm: bool,
    pub fps: f64,
    pub dropped_frames: u64,
    pub buffered_secs: f64,
    pub buffered_bytes: usize,
    pub media_name: String,
    pub source_width: u32,
    pub source_height: u32,
    pub decode_label: String,
    pub sample_rate: u32,
    pub channels: u16,

    /// 是否开启底部轻量观影控制条（按 Tab 键呼出）
    pub show_bottom_bar: bool,

    /// 是否开启左上角详细诊断面板（按 o 键呼出，500ms 节流刷新）
    pub show_stats: bool,

    /// 是否开启快捷键帮助浮层（按 ? 或 F1 键呼出）
    pub show_help: bool,

    /// 快捷键帮助浮层当前滚动偏移
    pub help_scroll: usize,

    /// 是否开启 LUT 列表选择浮层（按 C 键呼出）
    pub show_lut_menu: bool,

    /// LUT 列表浮层当前高亮光标索引
    pub lut_cursor: usize,

    /// 非默认色彩滤镜提示标签（仅非原画时展示，保持常态极简）
    pub filter_label: Option<String>,

    /// 非默认画面方向变换标签（如 "90° + 水平镜像"）
    pub transform_label: Option<String>,

    /// 当前倍速 (1.0 为原速)
    pub speed: f64,

    /// A-B 片段循环起止时间 (None 表示未设定)
    pub ab_loop: (Option<f64>, Option<f64>),

    /// 精确跳转时间输入缓冲 (Some 表示处于 g 键输入弹窗状态)
    pub goto_input: Option<String>,

    /// 播放中命令输入缓冲 (Some 表示处于 : 命令窗口状态)
    pub command_input: Option<String>,

    /// 是否处于局部缩放与平移模式
    pub zoom_mode: bool,

    /// 当前局部缩放倍率 (1.0 为原大小)
    pub zoom_level: f64,

    /// 跨目录手动加载字幕路径输入缓冲
    pub sub_path_input: Option<String>,

    /// 拖入外部字幕时的底部确认提示文本（文件名）
    pub sub_confirm_prompt: Option<String>,

    /// 当前激活的瞬态动作浮层
    pub active_popup: Option<OsdPopup>,

    /// 当前 OSD 是否处于可见显示状态（用于在关闭/超时帧精准发出整行擦除指令）
    pub is_visible: bool,

    /// 上次渲染 OSD 所在行号（若终端大小改变，自动擦除旧行）
    pub last_rendered_row: u16,

    /// 兼容字段（用于清理旧版多行残余）
    pub lines_to_clear: u16,

    /// 可配置 OSD 外观参数（从 config.toml 同步）
    pub osd_font_size: f32,
    pub osd_position: OsdPosition,
    pub osd_bar: bool,
    pub osd_seek_percent: bool,
    pub colors: ColorTheme,
    pub cell_px: (u16, u16),
    pub lang: Lang,

    /// 视频区 Toast 与左上角诊断面板渲染状态
    toast_visible: bool,
    toast_kitty_active: bool,
    last_toast_key: String,
    pub just_cleared_toast: bool,
    diag_visible: bool,
    diag_lines_rendered: u16,
    last_diag_draw: Option<Instant>,
}

impl Default for OsdState {
    fn default() -> Self {
        Self {
            paused: false,
            current_secs: 0.0,
            total_secs: 0.0,
            volume: 1.0,
            muted: false,
            mode: RenderMode::Auto,
            kitty_shm: false,
            fps: 0.0,
            dropped_frames: 0,
            buffered_secs: 0.0,
            buffered_bytes: 0,
            media_name: String::new(),
            source_width: 0,
            source_height: 0,
            decode_label: "S/W".to_string(),
            sample_rate: 48000,
            channels: 2,
            show_bottom_bar: false,
            show_stats: false,
            show_help: false,
            help_scroll: 0,
            show_lut_menu: false,
            lut_cursor: 0,
            filter_label: None,
            transform_label: None,
            speed: 1.0,
            ab_loop: (None, None),
            goto_input: None,
            command_input: None,
            zoom_mode: false,
            zoom_level: 1.0,
            sub_path_input: None,
            sub_confirm_prompt: None,
            active_popup: None,
            is_visible: false,
            last_rendered_row: 0,
            lines_to_clear: 0,
            osd_font_size: 28.0,
            osd_position: OsdPosition::TopLeft,
            osd_bar: true,
            osd_seek_percent: true,
            colors: ColorTheme::default(),
            cell_px: (10, 20),
            lang: Lang::ZhCn,
            toast_visible: false,
            toast_kitty_active: false,
            last_toast_key: String::new(),
            just_cleared_toast: false,
            diag_visible: false,
            diag_lines_rendered: 0,
            last_diag_draw: None,
        }
    }
}

impl OsdState {
    /// 非 Kitty 模式下顶部诊断面板占用的固定行数（与下方视频区域零重叠）
    pub const NON_KITTY_DIAG_ROWS: u16 = 6;

    pub fn new(mode: RenderMode, volume: f32, muted: bool) -> Self {
        Self {
            mode,
            volume,
            muted,
            ..Self::default()
        }
    }

    /// 触发快进/快退浮层反馈（1.5 秒自动淡出）
    pub fn trigger_seek(&mut self, delta_secs: i64) {
        self.active_popup = Some(OsdPopup::new(
            OsdPopupKind::Seek { delta_secs },
            Duration::from_millis(1500),
        ));
    }

    /// 触发音量调节浮层反馈（1.5 秒自动淡出）
    pub fn trigger_volume(&mut self, delta: f32) {
        self.active_popup = Some(OsdPopup::new(
            OsdPopupKind::Volume { delta },
            Duration::from_millis(1500),
        ));
    }

    /// 触发静音浮层反馈（1.5 秒自动淡出）
    pub fn trigger_mute(&mut self, muted: bool) {
        self.active_popup = Some(OsdPopup::new(
            OsdPopupKind::Mute { muted },
            Duration::from_millis(1500),
        ));
    }

    /// 触发暂停/恢复浮层反馈
    pub fn trigger_pause(&mut self, paused: bool) {
        if paused {
            // 暂停状态直接由底部时间轴呈现，不再覆盖右上角 Toast
            if matches!(
                self.active_popup.as_ref().map(|p| &p.kind),
                Some(OsdPopupKind::Resume)
            ) {
                self.active_popup = None;
            }
        } else {
            // 恢复播放闪烁 0.8 秒后快速隐退，归还画面
            self.active_popup = Some(OsdPopup::new(
                OsdPopupKind::Resume,
                Duration::from_millis(800),
            ));
        }
    }

    /// 触发渲染模式切换浮层反馈（1.5 秒自动淡出）
    pub fn trigger_mode(&mut self, mode: RenderMode) {
        self.active_popup = Some(OsdPopup::new(
            OsdPopupKind::Mode(mode),
            Duration::from_millis(1500),
        ));
    }

    /// 触发色彩风格滤镜切换浮层反馈（1.8 秒自动淡出）
    pub fn trigger_filter(&mut self, label: String, hue_deg: Option<u16>) {
        self.active_popup = Some(OsdPopup::new(
            OsdPopupKind::Filter { label, hue_deg },
            Duration::from_millis(1800),
        ));
    }

    /// 触发 A-B 循环浮层反馈（1.8 秒自动淡出）
    pub fn trigger_ab_loop(&mut self, a: Option<f64>, b: Option<f64>) {
        self.active_popup = Some(OsdPopup::new(
            OsdPopupKind::AbLoop { a, b },
            Duration::from_millis(1800),
        ));
    }

    /// 触发倍速切换浮层反馈（1.5 秒自动淡出）
    pub fn trigger_speed(&mut self, speed: f64) {
        self.active_popup = Some(OsdPopup::new(
            OsdPopupKind::Speed(speed),
            Duration::from_millis(1500),
        ));
    }

    /// 触发通用短消息提示（1.5 秒自动淡出）
    pub fn trigger_notice(&mut self, msg: impl Into<String>) {
        self.active_popup = Some(OsdPopup::new(
            OsdPopupKind::Notice(msg.into()),
            Duration::from_millis(1500),
        ));
    }

    /// 当主循环清理全部 Kitty 贴图 (a=d,d=A) 时调用，确保像素 Toast 能立刻重绘
    pub fn invalidate_kitty_layers(&mut self) {
        self.toast_kitty_active = false;
        self.last_toast_key.clear();
    }

    /// 切换左上角详细诊断面板 (o)
    pub fn toggle_stats(&mut self) {
        self.show_stats = !self.show_stats;
        if self.show_stats {
            self.last_diag_draw = None;
        }
    }

    /// 切换底部轻量观影控制条 (Tab)
    pub fn toggle_bottom_bar(&mut self) {
        self.show_bottom_bar = !self.show_bottom_bar;
    }

    /// 核心渲染生成器（兼容无像素字体场景及单元测试）
    #[allow(dead_code)]
    pub fn render(&mut self, term_w: u16, term_h: u16) -> Option<String> {
        self.render_with_pixel(term_w, term_h, None)
    }

    /// 核心渲染生成器：双通道分离设计 + Kitty 真像素自由字号支持
    /// 1. 底部通道 (term_h)：无死黑条，Kitty 模式下激活时自动叠加平滑 Alpha 渐变暗角遮罩
    /// 2. 右上角通道 (row 2)：无死黑底框；Kitty 模式下支持可调字号抗锯齿描边字体，其他模式自动回退透明文本
    pub fn render_with_pixel(
        &mut self,
        term_w: u16,
        term_h: u16,
        pixel_font: Option<&mut PixelFontRenderer>,
    ) -> Option<String> {
        if term_w < 10 || term_h < 1 {
            return None;
        }
        self.just_cleared_toast = false;

        // 1. 检查右上角 Toast 是否超时过期（即便处于暂停态也允许 Toast 自动淡出）
        if let Some(popup) = &self.active_popup {
            if popup.is_expired() {
                self.active_popup = None;
            }
        }

        let active_toast = self.active_popup.as_ref().map(|p| p.kind.clone());
        let is_seek = matches!(active_toast, Some(OsdPopupKind::Seek { .. }));
        let show_bottom = self.command_input.is_some()
            || self.zoom_mode
            || self.goto_input.is_some()
            || self.sub_path_input.is_some()
            || self.sub_confirm_prompt.is_some()
            || self.show_bottom_bar
            || self.paused
            || (self.osd_bar && is_seek);

        // 2. 无任何通道需要显示：若上一帧可见则发出精准擦除序列并清理 Kitty 图层
        if !show_bottom && active_toast.is_none() && !self.show_stats {
            if self.is_visible
                || self.lines_to_clear > 0
                || self.toast_visible
                || self.toast_kitty_active
                || self.diag_visible
            {
                let mut clear_seq = String::with_capacity(128);
                if self.toast_kitty_active {
                    clear_kitty_id(&mut clear_seq, KITTY_TOAST_ID);
                    self.toast_kitty_active = false;
                    self.last_toast_key.clear();
                }
                if self.is_visible || self.lines_to_clear > 0 {
                    let _ = write!(clear_seq, "{C_RESET}\x1b[{term_h};1H\x1b[2K");
                    if self.last_rendered_row > 0 && self.last_rendered_row != term_h {
                        let _ = write!(clear_seq, "\x1b[{};1H\x1b[2K", self.last_rendered_row);
                        self.last_rendered_row = 0;
                    }
                }
                if self.toast_visible {
                    let _ = write!(clear_seq, "{C_RESET}\x1b[2;1H\x1b[2K");
                    self.toast_visible = false;
                    self.just_cleared_toast = true;
                }
                if self.diag_visible {
                    clear_diag_lines(&mut clear_seq, self.diag_lines_rendered);
                    self.diag_visible = false;
                    self.diag_lines_rendered = 0;
                    self.just_cleared_toast = true;
                }
                self.is_visible = false;
                self.lines_to_clear = 0;
                return Some(clear_seq);
            }
            return None;
        }

        let mut out = String::with_capacity(1024);

        // 3. 底部通道渲染（Tab 轻量状态栏 / 暂停 / 进度条，全透明无死黑条）
        if show_bottom {
            self.is_visible = true;
            self.lines_to_clear = 1;

            if self.last_rendered_row > 0 && self.last_rendered_row != term_h {
                let _ = write!(out, "{C_RESET}\x1b[{};1H\x1b[2K", self.last_rendered_row);
            }
            self.last_rendered_row = term_h;
            let _ = write!(out, "{C_RESET}\x1b[{term_h};1H\x1b[2K");

            let i18n = I18n(self.lang);
            if let Some(buf) = &self.command_input {
                let hint = i18n.tr("osd.cmd_hint");
                let _ = write!(
                    out,
                    " {C_CYAN}:{C_RESET} {C_TEXT_MAIN}{buf}_{C_RESET}   {C_TEXT_DIM}{hint}{C_RESET}"
                );
            } else if self.zoom_mode {
                let hint = i18n.tr("osd.zoom_hint");
                let _ = write!(
                    out,
                    " {C_CYAN}[ZOOM {:.2}x]{C_RESET}   {C_TEXT_MAIN}{hint}{C_RESET}",
                    self.zoom_level
                );
            } else if let Some(buf) = &self.sub_path_input {
                let prompt = i18n.osd_sub_path_prompt();
                let hint = i18n.osd_sub_path_hint();
                let reserved = str_width(prompt) + str_width(hint) + 10;
                let avail = (term_w as usize).saturating_sub(reserved).max(10);
                let shown = tail_to_width(buf, avail);
                let _ = write!(
                    out,
                    " {C_CYAN}{prompt}{C_RESET} {C_TEXT_MAIN}{shown}_{C_RESET}  {C_TEXT_DIM}{hint}{C_RESET}"
                );
            } else if let Some(name) = &self.sub_confirm_prompt {
                let prompt = i18n.osd_sub_confirm_prompt();
                let hint = i18n.osd_sub_confirm_hint();
                let reserved = str_width(prompt) + str_width(hint) + 8;
                let avail = (term_w as usize).saturating_sub(reserved).max(10);
                let shown = truncate_to_width(name, avail);
                let _ = write!(
                    out,
                    " {C_CYAN}{prompt}{C_RESET} {C_TEXT_MAIN}{shown}{C_RESET}  {C_YELLOW}{hint}{C_RESET}"
                );
            } else if let Some(buf) = &self.goto_input {
                let tot = format_duration(self.total_secs);
                let prompt = i18n.osd_goto_prompt();
                let meta = i18n.osd_goto_meta(&tot);
                let hint = i18n.osd_goto_hint();
                let _ = write!(
                    out,
                    " {C_CYAN}{prompt}{C_RESET} {C_TEXT_MUTED}{meta}{C_RESET} {C_TEXT_MAIN}{buf}_{C_RESET}   {C_TEXT_DIM}{hint}{C_RESET}"
                );
            } else if self.show_bottom_bar {
                self.render_stats_hud(&mut out, term_w);
            } else {
                self.render_pause_hud(&mut out, term_w);
            }
        } else if self.is_visible {
            let _ = write!(out, "{C_RESET}\x1b[{term_h};1H\x1b[2K");
            self.is_visible = false;
            self.lines_to_clear = 0;
        }

        // 4. 左上角详细诊断面板 (o 键，500ms 节流刷新，零额外光栅化开销)
        if self.show_stats {
            let should_draw = !self.diag_visible
                || self
                    .last_diag_draw
                    .map_or(true, |t| t.elapsed() >= Duration::from_millis(500));
            if should_draw {
                let lines = self.render_diag_overlay(&mut out, term_w, term_h);
                self.diag_visible = true;
                self.diag_lines_rendered = lines;
                self.last_diag_draw = Some(Instant::now());
            }
        } else if self.diag_visible {
            clear_diag_lines(&mut out, self.diag_lines_rendered);
            self.diag_visible = false;
            self.diag_lines_rendered = 0;
            self.just_cleared_toast = true;
        }

        // 5. 视频区左上角/右上角 Toast 通道渲染（默认白色描边字；若左上角正显示诊断面板则自动避让到右上角）
        if let Some(toast_kind) = active_toast {
            let effective_pos = if self.show_stats && self.osd_position == OsdPosition::TopLeft {
                OsdPosition::TopRight
            } else {
                self.osd_position
            };
            let mut rendered_pixel = false;
            if self.mode == RenderMode::Kitty {
                if let Some(pf) = pixel_font {
                    let (plain_text, rgb) = self.toast_plain_and_color(toast_kind.clone());
                    let key = format!(
                        "{plain_text}|{term_w}|{:.1}|{}|{:02x}{:02x}{:02x}",
                        self.osd_font_size,
                        effective_pos.as_str(),
                        rgb[0],
                        rgb[1],
                        rgb[2]
                    );
                    if !self.toast_kitty_active || self.last_toast_key != key {
                        if let Some(seq) = pf.render_toast_kitty(
                            KITTY_TOAST_ID,
                            &plain_text,
                            self.osd_font_size,
                            rgb,
                            effective_pos,
                            term_w,
                            self.cell_px,
                        ) {
                            if self.toast_visible {
                                let _ = write!(out, "{C_RESET}\x1b[2;1H\x1b[2K");
                                self.toast_visible = false;
                            }
                            out.push_str(&seq);
                            self.toast_kitty_active = true;
                            self.last_toast_key = key;
                            rendered_pixel = true;
                        }
                    } else {
                        rendered_pixel = true;
                    }
                }
            }

            if !rendered_pixel {
                if self.toast_kitty_active {
                    clear_kitty_id(&mut out, KITTY_TOAST_ID);
                    self.toast_kitty_active = false;
                    self.last_toast_key.clear();
                }
                self.toast_visible = true;
                let pill = self.format_toast_pill(toast_kind);
                if self.mode != RenderMode::Kitty {
                    // 非 Kitty 模式：直接借用底部预留行 (term_h) 显示瞬态气泡，零遮挡视频且不被 Sixel 覆盖
                    let _ = write!(out, "{C_RESET}\x1b[{term_h};1H\x1b[2K {pill}");
                } else {
                    let vis = visible_len(&pill);
                    let col = match effective_pos {
                        OsdPosition::TopLeft => 2,
                        OsdPosition::TopRight => term_w.saturating_sub(vis as u16 + 1).max(1),
                    };
                    if !self.show_stats {
                        let _ = write!(out, "{C_RESET}\x1b[2;1H\x1b[2K");
                    }
                    let _ = write!(out, "{C_RESET}\x1b[2;{col}H{pill}");
                }
            }
        } else {
            if self.toast_kitty_active {
                clear_kitty_id(&mut out, KITTY_TOAST_ID);
                self.toast_kitty_active = false;
                self.last_toast_key.clear();
            }
            if self.toast_visible {
                if self.mode != RenderMode::Kitty {
                    if !self.show_bottom_bar && !self.paused {
                        let _ = write!(out, "{C_RESET}\x1b[{term_h};1H\x1b[2K");
                    }
                } else if !self.show_stats {
                    let _ = write!(out, "{C_RESET}\x1b[2;1H\x1b[2K");
                }
                self.toast_visible = false;
                self.just_cleared_toast = true;
            }
        }

        out.push_str(C_RESET);
        Some(out)
    }

    /// 渲染 Tab 轻量观影状态栏（移除多余的左下角 vtplay 标识，聚焦模式/音量/色彩/倍速/进度）
    fn render_stats_hud(&self, out: &mut String, term_w: u16) {
        let cur = format_duration(self.current_secs);
        let tot = format_duration(self.total_secs);
        let pct = if self.total_secs > 0.0 {
            ((self.current_secs / self.total_secs) * 100.0).clamp(0.0, 100.0) as u32
        } else {
            0
        };

        let c_text = ColorTheme::ansi_fg(&self.colors.text, "#e6ebf5");
        let c_prog = ColorTheme::ansi_fg(&self.colors.progress, "#89dceb");
        let c_vol = ColorTheme::ansi_fg(&self.colors.volume, "#fab387");
        let c_spd = ColorTheme::ansi_fg(&self.colors.speed, "#89dceb");
        let c_flt = ColorTheme::ansi_fg(&self.colors.filter, "#fab387");

        let mode_desc = match self.mode {
            RenderMode::Kitty => "Kitty",
            RenderMode::Sixel => "Sixel",
            RenderMode::Sextant => "Sextant",
            RenderMode::HalfBlock => "HalfBlock",
            RenderMode::Braille => "Braille",
            RenderMode::Ascii => "ASCII",
            _ => "Auto",
        };

        let vol_pct = (self.volume * 100.0).round() as u32;
        let vol_str = if self.muted {
            format!("{C_RED}MUTED{C_RESET}")
        } else {
            format!("{c_vol}VOL {vol_pct}%{C_RESET}")
        };

        let filter_str = self
            .filter_label
            .as_deref()
            .map(|l| format!(" {C_TEXT_DIM}│{C_RESET} {c_flt}{l}{C_RESET}"))
            .unwrap_or_default();
        let speed_str = if (self.speed - 1.0).abs() > 0.01 {
            format!(" {C_TEXT_DIM}│{C_RESET} {c_spd}{:.2}x{C_RESET}", self.speed)
        } else {
            String::new()
        };

        let left_text = format!(
            " {c_text}{cur}{C_TEXT_DIM}/{C_TEXT_MUTED}{tot} {C_TEXT_DIM}({pct}%){C_RESET} "
        );
        let right_text = format!(
            " {C_GREEN}{:.1} FPS{C_RESET} {C_TEXT_DIM}│{C_RESET} {C_PURPLE}{mode_desc}{C_RESET} {C_TEXT_DIM}│{C_RESET} {C_TEXT_MUTED}{}{C_RESET}{filter_str}{speed_str} {C_TEXT_DIM}│{C_RESET} {vol_str} ",
            self.fps, self.decode_label
        );
        let needed_len = visible_len(&left_text) + visible_len(&right_text) + 2;

        if (term_w as usize) >= needed_len + 8 {
            let rail_len = (term_w as usize).saturating_sub(needed_len);
            out.push_str(&left_text);
            render_rail_ab(
                out,
                rail_len,
                self.current_secs,
                self.buffered_secs,
                self.total_secs,
                &c_prog,
                self.ab_loop,
            );
            out.push(' ');
            out.push_str(&right_text);
        } else if term_w >= 60 {
            out.push_str(&left_text);
            out.push_str(&right_text);
        } else {
            let _ = write!(
                out,
                " {c_text}{cur}{C_TEXT_DIM}/{C_TEXT_MUTED}{tot} {vol_str} "
            );
        }
    }

    /// 渲染左上角详细诊断信息面板（按 o 键呼出，对齐 mpv stats 信息结构，500ms 节流）
    fn render_diag_overlay(&self, out: &mut String, term_w: u16, term_h: u16) -> u16 {
        let mode_desc = match self.mode {
            RenderMode::Kitty => {
                if self.kitty_shm {
                    "Kitty (SHM t=s)"
                } else {
                    "Kitty (Base64)"
                }
            }
            RenderMode::Sixel => I18n(self.lang).tr("osd.mode_sixel_diag"),
            RenderMode::Sextant => "Sextant (2×3)",
            RenderMode::HalfBlock => "HalfBlock",
            RenderMode::Braille => "Braille (2×4)",
            RenderMode::Ascii => "ASCII",
            _ => "Auto",
        };
        let mb = (self.buffered_bytes as f64) / (1024.0 * 1024.0);
        let cur = format_duration(self.current_secs);
        let tot = format_duration(self.total_secs);
        let vol_pct = (self.volume * 100.0).round() as u32;
        let file_name = if self.media_name.is_empty() {
            "-"
        } else {
            &self.media_name
        };

        let lines = [
            format!("File: {file_name}"),
            format!(
                "Pos: {cur} / {tot}   Cache: {:.1}s ({mb:.1} MiB)",
                self.buffered_secs
            ),
            format!(
                "Display: {mode_desc}   FPS: {:.1}   Dropped: {}",
                self.fps, self.dropped_frames
            ),
            format!(
                "Video: {}x{}   Decode: {}   Filter: {}   Dir: {}",
                self.source_width,
                self.source_height,
                self.decode_label,
                self.filter_label.as_deref().unwrap_or_else(|| I18n(self.lang).osd_orig_filter()),
                self.transform_label.as_deref().unwrap_or("0°")
            ),
            format!(
                "Audio: {}Hz {}ch   Vol: {}%   Speed: {:.2}x",
                self.sample_rate, self.channels, vol_pct, self.speed
            ),
        ];

        let max_w = (term_w as usize).saturating_sub(2).max(1);
        let start_row = if self.mode == RenderMode::Kitty { 2 } else { 1 };
        let mut rendered = 0u16;
        for (idx, line) in lines.iter().enumerate() {
            let row = start_row + idx as u16;
            if row >= term_h {
                break;
            }
            let padded = pad_to_width(&format!(" {line}"), max_w);
            let _ = write!(out, "\x1b[{row};1H{C_BAR_BG}{C_TEXT_MAIN}{padded}{C_RESET}");
            rendered += 1;
        }
        rendered
    }

    /// 渲染透明底部时间轴（无死黑通栏；仅当处于暂停或非默认状态时展示轻量微标）
    fn render_pause_hud(&self, out: &mut String, term_w: u16) {
        let cur = format_duration(self.current_secs);
        let tot = format_duration(self.total_secs);

        let c_flt = ColorTheme::ansi_fg(&self.colors.filter, "#fab387");
        let c_spd = ColorTheme::ansi_fg(&self.colors.speed, "#89dceb");
        let c_ab = ColorTheme::ansi_fg(&self.colors.ab_loop, "#a6e3a1");
        let c_pause = ColorTheme::ansi_fg(&self.colors.pause, "#f9e2af");
        let c_prog = ColorTheme::ansi_fg(&self.colors.progress, "#89dceb");
        let c_text = ColorTheme::ansi_fg(&self.colors.text, "#e6ebf5");

        let mut extra = String::new();
        let mut extra_len = 0usize;
        if let Some(lbl) = self.filter_label.as_deref() {
            let tag = format!(" {c_flt}[{lbl}]{C_RESET}");
            extra_len += visible_len(&tag);
            extra.push_str(&tag);
        }
        if (self.speed - 1.0).abs() > 0.01 {
            let tag = format!(" {c_spd}[{:.2}x]{C_RESET}", self.speed);
            extra_len += visible_len(&tag);
            extra.push_str(&tag);
        }
        if let (Some(a), Some(b)) = self.ab_loop {
            let tag = format!(
                " {c_ab}[A-B {}~{}]{C_RESET}",
                format_duration(a),
                format_duration(b)
            );
            extra_len += visible_len(&tag);
            extra.push_str(&tag);
        } else if let Some(a) = self.ab_loop.0 {
            let tag = format!(" {C_YELLOW}[A:{}]{C_RESET}", format_duration(a));
            extra_len += visible_len(&tag);
            extra.push_str(&tag);
        }
        if self.muted {
            let tag = format!(" {C_RED}{}{C_RESET}", I18n(self.lang).osd_muted_tag());
            extra_len += visible_len(&tag);
            extra.push_str(&tag);
        }

        let (left, left_visible_len, rail_color) = if self.paused {
            (
                format!(
                    " {c_pause}|| PAUSED{C_RESET}  {c_text}{cur}{C_TEXT_DIM}/{C_TEXT_MUTED}{tot}{C_RESET}  "
                ),
                10 + 2 + cur.len() + 1 + tot.len() + 2,
                c_pause.as_str(),
            )
        } else {
            (
                format!(
                    " {c_prog}{cur}{C_RESET} {C_TEXT_DIM}/{C_RESET} {C_TEXT_MUTED}{tot}{C_RESET}  "
                ),
                1 + cur.len() + 3 + tot.len() + 2,
                c_prog.as_str(),
            )
        };

        let fixed_len = left_visible_len + extra_len + 3;
        let rail_len = (term_w as usize).saturating_sub(fixed_len);

        out.push_str(&left);
        if rail_len >= 8 {
            render_rail_ab(
                out,
                rail_len,
                self.current_secs,
                self.buffered_secs,
                self.total_secs,
                rail_color,
                self.ab_loop,
            );
            out.push(' ');
        }
        if !extra.is_empty() {
            out.push_str(&extra);
            out.push(' ');
        }
    }

    /// 生成纯文本 Toast 内容与 RGB 配色（默认纯净白色，可在 [colors] 自定义，无任何黑底框）
    fn toast_plain_and_color(&self, kind: OsdPopupKind) -> (String, [u8; 3]) {
        let default_toast =
            ColorTheme::parse_hex_rgb(&self.colors.toast).unwrap_or([230, 235, 245]);
        let text = match kind {
            OsdPopupKind::Seek { .. } => {
                let cur = format_duration(self.current_secs);
                if self.total_secs > 0.0 {
                    let tot = format_duration(self.total_secs);
                    if self.osd_seek_percent {
                        let pct = ((self.current_secs / self.total_secs) * 100.0)
                            .clamp(0.0, 100.0)
                            .round() as u32;
                        format!("{cur} / {tot} ({pct}%)")
                    } else {
                        format!("{cur} / {tot}")
                    }
                } else {
                    cur
                }
            }
            OsdPopupKind::Volume { delta } => {
                let vol_pct = (self.volume * 100.0).round() as u32;
                let dp = (delta.abs() * 100.0).round() as u32;
                let arrow = if delta >= 0.0 { "+" } else { "-" };
                format!("Vol {vol_pct}% ({arrow}{dp}%)")
            }
            OsdPopupKind::Mute { muted } => {
                if muted {
                    "Muted".to_string()
                } else {
                    let pct = (self.volume * 100.0).round() as u32;
                    format!("Vol {pct}%")
                }
            }
            OsdPopupKind::Resume => "> PLAYING".to_string(),
            OsdPopupKind::Mode(mode) => {
                let desc = match mode {
                    RenderMode::Kitty => "Kitty GPU",
                    RenderMode::Sixel => I18n(self.lang).tr("osd.mode_sixel_toast"),
                    RenderMode::Sextant => "Sextant 2x3",
                    RenderMode::HalfBlock => "HalfBlock",
                    RenderMode::Braille => "Braille 2x4",
                    RenderMode::Ascii => "ASCII",
                    _ => "Auto",
                };
                format!("Mode: {desc}")
            }
            OsdPopupKind::Filter { label, hue_deg } => {
                if let Some(deg) = hue_deg {
                    format!("{label} ({deg}°)")
                } else {
                    label.clone()
                }
            }
            OsdPopupKind::AbLoop { a, b } => match (a, b) {
                (Some(ta), Some(tb)) => {
                    format!("A-B {} ~ {}", format_duration(ta), format_duration(tb))
                }
                (Some(ta), None) => format!("A = {}", format_duration(ta)),
                _ => "A-B Cleared".to_string(),
            },
            OsdPopupKind::Speed(spd) => format!("{spd:.2}x"),
            OsdPopupKind::Notice(msg) => msg.clone(),
        };
        (text, default_toast)
    }

    /// 格式化视频区独立 Toast（纯透明无黑框，默认白色，供非 Kitty 字符模式回退使用）
    fn format_toast_pill(&self, kind: OsdPopupKind) -> String {
        let c_toast = ColorTheme::ansi_fg(&self.colors.toast, "#e6ebf5");
        let (plain, _) = self.toast_plain_and_color(kind);
        format!("{c_toast}{plain}{C_RESET}")
    }

    /// 渲染动态快捷键帮助浮层（自动反映 ~/.config/vtplay/config.toml 中当前生效的键位）
    pub fn render_help_overlay(
        term_w: u16,
        term_h: u16,
        rows: &[(String, String)],
        scroll: usize,
        kitty_mask: bool,
        lang: Lang,
    ) -> String {
        let i18n = I18n(lang);
        let box_w = (term_w as usize).saturating_sub(4).clamp(32, 66);
        let inner_w = box_w.saturating_sub(2);
        let max_rows = (term_h as usize).saturating_sub(7).max(4);
        let total = rows.len();
        let max_scroll = total.saturating_sub(max_rows);
        let eff_scroll = scroll.min(max_scroll);

        let key_w = 16usize.min(inner_w / 3);
        let desc_w = inner_w.saturating_sub(key_w + 3);
        let body_lines: Vec<(String, &str, &str)> = rows
            .iter()
            .skip(eff_scroll)
            .take(max_rows)
            .map(|(key, desc)| {
                let k_pad = pad_to_width(key, key_w);
                let d_pad = pad_to_width(desc, desc_w);
                let content = format!(
                    " {C_YELLOW}{k_pad}{C_RESET}{C_BAR_BG} {C_TEXT_MAIN}{d_pad} "
                );
                (content, C_BAR_BG, C_TEXT_MAIN)
            })
            .collect();

        let footer_info = if total > max_rows {
            format!(
                " {}/{} [↑/↓] ",
                (eff_scroll + body_lines.len()).min(total),
                total
            )
        } else {
            String::new()
        };
        Self::render_modal_box(
            term_w,
            term_h,
            box_w,
            i18n.osd_help_title(),
            i18n.osd_help_hint(),
            &body_lines,
            &footer_info,
            kitty_mask,
        )
    }

    /// 渲染 LUT 列表选择浮层（内置预设 + ~/.config/vtplay/luts/*.cube）
    pub fn render_lut_overlay(
        term_w: u16,
        term_h: u16,
        items: &[String],
        active_idx: usize,
        cursor_idx: usize,
        kitty_mask: bool,
        lang: Lang,
    ) -> String {
        let i18n = I18n(lang);
        let title = i18n.lut_menu_title(items.len());
        let hint = i18n.lut_menu_hint();
        let tagged: Vec<(String, bool)> = items
            .iter()
            .enumerate()
            .map(|(i, s)| (s.clone(), i == active_idx))
            .collect();
        Self::render_list_overlay(
            term_w,
            term_h,
            &title,
            hint,
            &tagged,
            cursor_idx,
            kitty_mask,
        )
    }

    /// 渲染外挂字幕选择浮层（同目录 .srt 列表 + 关闭字幕）
    pub fn render_sub_overlay(
        term_w: u16,
        term_h: u16,
        items: &[(String, bool)],
        cursor_idx: usize,
        kitty_mask: bool,
        lang: Lang,
    ) -> String {
        let i18n = I18n(lang);
        let title = i18n.sub_menu_title(items.len());
        let hint = i18n.sub_menu_hint();
        Self::render_list_overlay(term_w, term_h, &title, hint, items, cursor_idx, kitty_mask)
    }

    fn render_list_overlay(
        term_w: u16,
        term_h: u16,
        title: &str,
        hint: &str,
        items: &[(String, bool)],
        cursor_idx: usize,
        kitty_mask: bool,
    ) -> String {
        let box_w = (term_w as usize).saturating_sub(4).clamp(32, 58);
        let inner_w = box_w.saturating_sub(2);
        let max_rows = (term_h as usize).saturating_sub(7).max(4);
        let total = items.len();
        let scroll = if cursor_idx >= max_rows {
            (cursor_idx + 1).saturating_sub(max_rows)
        } else {
            0
        };

        let body_lines: Vec<(String, &str, &str)> = (scroll..total)
            .take(max_rows)
            .map(|idx| {
                let (item, is_active) = &items[idx];
                let is_cursor = idx == cursor_idx;
                let prefix = if is_cursor { ">" } else { " " };
                let mark = if *is_active { "*" } else { " " };
                let bg = if is_cursor { C_BADGE_BG } else { C_BAR_BG };
                let fg = if *is_active {
                    C_GREEN
                } else if is_cursor {
                    C_YELLOW
                } else {
                    C_TEXT_MAIN
                };
                let line = format!("{prefix} {mark} {item}");
                let padded = pad_to_width(&line, inner_w.saturating_sub(2));
                (format!(" {padded} "), bg, fg)
            })
            .collect();

        let footer_info = if total > max_rows {
            format!(" {}/{} ", cursor_idx + 1, total)
        } else {
            String::new()
        };
        Self::render_modal_box(
            term_w,
            term_h,
            box_w,
            title,
            hint,
            &body_lines,
            &footer_info,
            kitty_mask,
        )
    }

    /// 绘制带实心深色背景与边框的居中浮层弹窗，避免底层视频画面透出干扰阅读
    #[allow(clippy::too_many_arguments)]
    fn render_modal_box(
        term_w: u16,
        term_h: u16,
        box_w: usize,
        title: &str,
        hint: &str,
        body_lines: &[(String, &str, &str)],
        footer_info: &str,
        kitty_mask: bool,
    ) -> String {
        let mut out = String::with_capacity(3072);
        let inner_w = box_w.saturating_sub(2);
        let start_col = if term_w as usize > box_w + 2 {
            (term_w as usize - box_w) / 2 + 1
        } else {
            1
        };
        let box_h = 5 + body_lines.len();
        let top_row = if term_h as usize > box_h + 2 {
            (term_h as usize - box_h) / 2 + 1
        } else {
            1
        };

        if kitty_mask {
            // Kitty z=-1 实心底板（1x1 #12141a RGB 像素 "EhQa"），压在视频 z=-2 之上、前景文字之下
            let mask_rows = box_h.min(term_h as usize);
            let _ = write!(
                out,
                "\x1b[{top_row};{start_col}H\x1b_Ga=T,f=24,i=9004,s=1,v=1,c={box_w},r={mask_rows},z=-1,C=1,q=2;EhQa\x1b\\"
            );
        }

        let h_line = "─".repeat(inner_w);
        let title_pad = pad_to_width(&format!(" {title}"), inner_w);
        let hint_pad = pad_to_width(&format!(" {hint}"), inner_w);

        let _ = write!(
            out,
            "\x1b[{top_row};{start_col}H{C_BAR_BG}{C_BORDER}┌{h_line}┐{C_RESET}"
        );
        let r_title = top_row + 1;
        let _ = write!(
            out,
            "\x1b[{r_title};{start_col}H{C_BAR_BG}{C_BORDER}│{C_BADGE_BG}{C_CYAN}{title_pad}{C_BAR_BG}{C_BORDER}│{C_RESET}"
        );
        let r_hint = top_row + 2;
        let _ = write!(
            out,
            "\x1b[{r_hint};{start_col}H{C_BAR_BG}{C_BORDER}│{C_TEXT_MUTED}{hint_pad}{C_BORDER}│{C_RESET}"
        );
        let r_sep = top_row + 3;
        let _ = write!(
            out,
            "\x1b[{r_sep};{start_col}H{C_BAR_BG}{C_BORDER}├{h_line}┤{C_RESET}"
        );

        for (i, (content, bg, fg)) in body_lines.iter().enumerate() {
            let r = top_row + 4 + i;
            if r >= term_h as usize {
                break;
            }
            let _ = write!(
                out,
                "\x1b[{r};{start_col}H{C_BAR_BG}{C_BORDER}│{bg}{fg}{content}{C_BAR_BG}{C_BORDER}│{C_RESET}"
            );
        }

        let r_bot = (top_row + 4 + body_lines.len()).min(term_h as usize);
        if footer_info.is_empty() {
            let _ = write!(
                out,
                "\x1b[{r_bot};{start_col}H{C_BAR_BG}{C_BORDER}└{h_line}┘{C_RESET}"
            );
        } else {
            let info_w = str_width(footer_info);
            let left_dashes = inner_w.saturating_sub(info_w + 1);
            let left = "─".repeat(left_dashes);
            let right = if inner_w > info_w { "─" } else { "" };
            let _ = write!(
                out,
                "\x1b[{r_bot};{start_col}H{C_BAR_BG}{C_BORDER}└{left}{C_TEXT_MUTED}{footer_info}{C_BORDER}{right}┘{C_RESET}"
            );
        }
        out
    }
}

/// 从末尾保留指定显示列宽（超长时左侧加 `...`，避免长路径输入把底栏顶换行）
fn tail_to_width(s: &str, max_w: usize) -> String {
    if str_width(s) <= max_w {
        return s.to_string();
    }
    if max_w <= 3 {
        return ".".repeat(max_w);
    }
    let limit = max_w - 3;
    let mut rev_chars = Vec::new();
    let mut w = 0;
    for ch in s.chars().rev() {
        let cw = char_width(ch);
        if w + cw > limit {
            break;
        }
        rev_chars.push(ch);
        w += cw;
    }
    rev_chars.reverse();
    let mut out = String::from("...");
    for ch in rev_chars {
        out.push(ch);
    }
    out
}

/// 绘制三段式高精平滑细圆点轨道（支持 A-B 循环区间绿色高亮）
fn render_rail_ab(
    out: &mut String,
    rail_len: usize,
    current: f64,
    buffered_secs: f64,
    total: f64,
    active_color: &str,
    ab_loop: (Option<f64>, Option<f64>),
) {
    if rail_len == 0 {
        return;
    }

    let to_idx = |t: f64| -> usize {
        if total > 0.0 {
            ((rail_len.saturating_sub(1)) as f64 * (t / total).clamp(0.0, 1.0)).round() as usize
        } else {
            0
        }
    };

    let dot_idx = to_idx(current);
    let buf_idx = to_idx(current + buffered_secs).max(dot_idx);
    let ab_a = ab_loop.0.map(to_idx);
    let ab_b = ab_loop.1.map(to_idx);

    for i in 0..rail_len {
        if i == dot_idx {
            out.push_str(C_DOT);
            out.push('●');
        } else if ab_a == Some(i) || ab_b == Some(i) {
            out.push_str(C_GREEN);
            out.push('◆');
        } else if let (Some(a_i), Some(b_i)) = (ab_a, ab_b) {
            if i > a_i && i < b_i {
                out.push_str(C_GREEN);
                out.push('━');
            } else if i < dot_idx {
                out.push_str(active_color);
                out.push('━');
            } else if i <= buf_idx {
                out.push_str(C_BUFFERED);
                out.push('━');
            } else {
                out.push_str(C_TEXT_DIM);
                out.push('─');
            }
        } else if i < dot_idx {
            out.push_str(active_color);
            out.push('━');
        } else if i <= buf_idx {
            out.push_str(C_BUFFERED);
            out.push('━');
        } else {
            out.push_str(C_TEXT_DIM);
            out.push('─');
        }
    }
    out.push_str(C_RESET);
}

fn clear_kitty_id(out: &mut String, id: u32) {
    let _ = write!(out, "\x1b_Ga=d,d=i,i={id},q=2\x1b\\");
}

fn clear_diag_lines(out: &mut String, count: u16) {
    for row in 1..=(count + 1) {
        let _ = write!(out, "{C_RESET}\x1b[{row};1H\x1b[2K");
    }
}

/// 辅助计算含 ANSI 颜色转义序列的文本在终端中的实际可见字符宽度
fn visible_len(s: &str) -> usize {
    let mut in_escape = false;
    let mut count = 0;
    for ch in s.chars() {
        if ch == '\x1b' {
            in_escape = true;
        } else if in_escape {
            if ch == 'm' {
                in_escape = false;
            }
        } else {
            count += 1;
        }
    }
    count
}

/// 格式化时间戳为 MM:SS 或 HH:MM:SS
pub fn format_duration(seconds: f64) -> String {
    let secs = seconds.max(0.0) as u64;
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;

    if h > 0 {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_osd_hud_rendering() {
        let mut state = OsdState::new(RenderMode::Kitty, 0.85, false);
        state.total_secs = 7954.0;
        state.current_secs = 754.0;
        state.fps = 60.0;

        // 1. 静默状态应当返回 None
        assert!(state.render(100, 30).is_none());

        // 2. 快进触发（对齐 mpv 极简格式: 当前时间 / 总时间 (百分比%)）
        state.trigger_seek(10);
        let seek_hud = state.render(100, 30).expect("Seek HUD should render");
        assert!(seek_hud.contains("12:34"));
        assert!(seek_hud.contains("02:12:34"));
        assert!(seek_hud.contains("%)"));
        assert!(state.is_visible);

        // 3. 音量调节触发（右上角 Toast 独立显示，不抢占底部）
        state.trigger_volume(0.05);
        let vol_hud = state.render(100, 30).expect("Volume HUD should render");
        assert!(vol_hud.contains("85%"));
        assert!(vol_hud.contains("(+5%)"));

        // 4. 暂停触发
        state.paused = true;
        state.trigger_pause(true);
        let pause_hud = state.render(100, 30).expect("Pause HUD should render");
        assert!(pause_hud.contains("PAUSED"));

        // 5. 底部轻量状态栏触发（Tab）
        state.toggle_bottom_bar();
        let bar_hud = state.render(100, 30).expect("Bottom bar HUD should render");
        assert!(bar_hud.contains("12:34"));
        assert!(bar_hud.contains("Kitty"));

        // 6. 左上角诊断面板触发（o）
        state.toggle_stats();
        let stats_hud = state.render(100, 30).expect("Diag overlay should render");
        assert!(stats_hud.contains("Display:"));

        // 7. 恢复播放并测试 Tab / o 关闭后的彻底擦除
        state.paused = false;
        state.trigger_pause(false);
        state.active_popup = None; // 模拟已无瞬态浮层
        state.toggle_bottom_bar(); // 关闭 Tab
        state.toggle_stats(); // 关闭 o
        assert!(!state.show_bottom_bar);
        assert!(!state.show_stats);

        // 关闭后的首帧必须返回整行彻底擦除指令并转为隐藏状态
        let clear_hud = state
            .render(100, 30)
            .expect("Clear HUD command should be returned on close");
        assert!(clear_hud.contains("\x1b[2K"));
        assert!(!state.is_visible);

        // 7. 再次渲染应完全静默无输出（零开销纯净观影）
        assert!(state.render(100, 30).is_none());

        // 8. 验证所有 HUD 绝对不含换行符（防止终端意外卷屏）
        state.toggle_bottom_bar();
        let s = state.render(100, 30).unwrap();
        assert!(
            !s.contains('\n') && !s.contains('\r'),
            "OSD HUD must never contain newlines"
        );

        state.trigger_seek(5);
        let s = state.render(100, 30).unwrap();
        assert!(
            !s.contains('\n') && !s.contains('\r'),
            "Seek HUD must never contain newlines"
        );

        state.trigger_mute(true);
        let s = state.render(100, 30).unwrap();
        assert!(
            !s.contains('\n') && !s.contains('\r'),
            "Mute HUD must never contain newlines"
        );
    }

    #[test]
    fn test_popup_expiration_erases_line() {
        let mut state = OsdState::new(RenderMode::Kitty, 1.0, false);
        state.trigger_seek(5);
        assert!(state.render(80, 24).is_some());
        assert!(state.is_visible);

        // 模拟时间流逝导致浮层过期
        if let Some(popup) = &mut state.active_popup {
            popup.created_at = Instant::now() - Duration::from_secs(10);
        }

        // 过期后的第一帧必须发出清屏指令
        let clear = state
            .render(80, 24)
            .expect("Must return clear command on popup expiration");
        assert!(clear.contains("\x1b[2K"));
        assert!(!state.is_visible);

        // 随后帧恢复静默
        assert!(state.render(80, 24).is_none());
    }

    #[test]
    fn test_three_tier_progress_bar_and_cache_indicator() {
        let mut state = OsdState::new(RenderMode::Kitty, 1.0, false);
        state.total_secs = 1000.0;
        state.current_secs = 200.0;
        state.buffered_secs = 150.0;
        state.buffered_bytes = 45 * 1024 * 1024;
        state.toggle_stats();

        let s = state.render(120, 30).unwrap();
        assert!(s.contains("150.0s (45.0 MiB)"));

        state.toggle_bottom_bar();
        let bar = state.render(120, 30).unwrap();
        assert!(bar.contains(C_BUFFERED));
    }

    #[test]
    fn test_help_overlay_has_solid_modal_border_and_scroll() {
        let rows: Vec<(String, String)> = (0..20)
            .map(|i| (format!("k{i}"), format!("action {i}")))
            .collect();
        let s = OsdState::render_help_overlay(100, 16, &rows, 3, true, Lang::ZhCn);
        assert!(s.contains('┌'));
        assert!(s.contains('└'));
        assert!(s.contains(C_BAR_BG));
        assert!(s.contains("z=-1"));
        assert!(s.contains("k3"));
        assert!(!s.contains("k0"));
    }
}
