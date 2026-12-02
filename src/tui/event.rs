// 终端键盘输入与参数化动作映射模块
use crate::error::Result;
use crate::i18n::Lang;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyModifiers};
use std::time::Duration;

/// 播放器受支持的用户动作指令（支持参数化配置，如 seek +5 / seek -60 / volume +0.05）
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PlayerAction {
    /// 暂停 / 播放切换
    TogglePause,
    /// 跳转进度（单位：秒，正数为快进，负数为快退）
    Seek(i64),
    /// 音量微调（正数为增大，负数为减小）
    AdjustVolume(f32),
    /// 静音切换
    ToggleMute,
    /// 切换渲染模式（Kitty -> HalfBlock -> Braille -> Ascii 轮转）
    CycleRenderMode,
    /// 运行时切换硬件/软件解码 (默认 h)
    ToggleHwdec,
    /// 切换色彩风格滤镜（原画 -> 黑白反差 -> 自定义拧色 -> 外部 .cube）
    CycleColorFilter,
    /// 打开 / 关闭 LUT 列表选择浮层 (C)
    ToggleLutMenu,
    /// 实时旋转自定义留色色相角度（度）
    AdjustFilterHue(i16),
    /// 画面顺时针旋转指定角度（度；0 表示重置为 0°）
    Rotate(i16),
    /// 切换水平镜像翻转 (M)
    ToggleFlipH,
    /// 切换垂直翻转 (V)
    ToggleFlipV,
    /// 切换 OSD 详细诊断面板 (o)
    ToggleOsd,
    /// 切换底部轻量观影控制条 (Tab)
    ToggleBottomBar,
    /// 开关内置快捷键帮助浮层
    ToggleHelp,
    /// 一键重置默认画面与播放状态（原画 / 1.0x / 清除 A-B 循环）
    ResetState,
    /// Esc 分层退回/关闭浮层（若无浮层则忽略，避免误退）
    BackOrClose,
    /// 开关右侧分屏播放列表
    TogglePlaylist,
    /// 播放列表光标上移 / 下移 (Shift+↑/↓ 或 k/j)
    PlaylistUp,
    PlaylistDown,
    /// 播放列表 Tab 上一栏 / 下一栏 / 直达指定栏 (Shift+←/→ 或 1/2/3)
    PlaylistTabPrev,
    PlaylistTabNext,
    PlaylistTabSelect(usize),
    /// 播放列表确认播放当前光标选中项 (Enter)
    PlaylistPlaySelected,
    /// 从当前列表/收藏夹移除选中项 (Delete/Backspace)
    PlaylistRemoveSelected,
    /// 收藏/取消收藏当前或选中视频 (f)
    ToggleFavorite,
    /// 切换自动连播下一集开关 (a)
    ToggleAutoNext,
    /// 盲切下一集 / 上一集 (> / <)
    NextTrack,
    PrevTrack,
    /// A-B 片段循环三态切换
    AbLoop,
    /// 弹出时间输入框精确跳转 (默认 g)
    GotoTime,
    /// 播放倍速调节（相对增减，如 speed +0.1 / speed -0.1）
    AdjustSpeed(f32),
    /// 直接定速（如 speed =2.0 / speed =0.5）
    SetSpeed(f32),
    /// 按默认步进加速 / 减速 / 重置（兼容别名）
    SpeedUp,
    SpeedDown,
    SpeedReset,
    /// 开关外挂字幕 (s)
    ToggleSubtitles,
    /// 打开 / 关闭外挂字幕选择列表 (S)
    ToggleSubMenu,
    /// 调整外挂字幕时间延迟（秒，正数为推迟，负数为提前）
    SubDelay(f64),
    /// 按默认步进提前 / 推迟字幕（跟随 config.toml [subtitle].delay_step，默认 100ms）
    SubDelayEarlier,
    SubDelayLater,
    /// 退出播放
    Quit,
    /// 无需响应的按键
    None,
}

/// 可序列化的按键组合定义
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyCombo {
    pub code: KeyCode,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

impl KeyCombo {
    pub const fn new(code: KeyCode) -> Self {
        Self {
            code,
            shift: false,
            ctrl: false,
            alt: false,
        }
    }

    pub const fn with_shift(code: KeyCode) -> Self {
        Self {
            code,
            shift: true,
            ctrl: false,
            alt: false,
        }
    }

    pub const fn with_ctrl(code: KeyCode) -> Self {
        Self {
            code,
            shift: false,
            ctrl: true,
            alt: false,
        }
    }

    /// 判断终端传入的 KeyEvent 是否匹配当前键位组合
    pub fn matches(&self, key: KeyEvent) -> bool {
        let ev_ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let ev_alt = key.modifiers.contains(KeyModifiers::ALT);
        let ev_shift = key.modifiers.contains(KeyModifiers::SHIFT);

        if self.ctrl != ev_ctrl || self.alt != ev_alt {
            return false;
        }

        // 字母/符号键在终端里按 Shift 会直接表现为大写字母或符号（如 'R'、'?'、'{'、'>'），
        // 此时不额外要求 shift 标志；方向键/功能键则需要严格匹配 shift 修饰符。
        match self.code {
            KeyCode::Char(c) => {
                if let KeyCode::Char(ev_c) = key.code {
                    ev_c == c
                } else {
                    false
                }
            }
            _ => key.code == self.code && self.shift == ev_shift,
        }
    }

    /// 格式化为配置文件与帮助浮层可读字符串
    pub fn format_name(&self) -> String {
        let mut prefix = String::new();
        if self.ctrl {
            prefix.push_str("ctrl+");
        }
        if self.alt {
            prefix.push_str("alt+");
        }
        if self.shift && !matches!(self.code, KeyCode::Char(_)) {
            prefix.push_str("shift+");
        }
        let key_part = match self.code {
            KeyCode::Char(' ') => "space".to_string(),
            KeyCode::Char(c) => c.to_string(),
            KeyCode::Left => "left".to_string(),
            KeyCode::Right => "right".to_string(),
            KeyCode::Up => "up".to_string(),
            KeyCode::Down => "down".to_string(),
            KeyCode::Enter => "enter".to_string(),
            KeyCode::Esc => "esc".to_string(),
            KeyCode::Tab => "tab".to_string(),
            KeyCode::Backspace => "backspace".to_string(),
            KeyCode::Delete => "delete".to_string(),
            KeyCode::F(n) => format!("f{n}"),
            other => format!("{other:?}").to_lowercase(),
        };
        format!("{prefix}{key_part}")
    }
}

/// 解析配置文件中的按键字符串（如 "right", "shift+up", "ctrl+c", "R", "?"）
pub fn parse_key_combo(spec: &str) -> Option<KeyCombo> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return None;
    }

    // 处理单独的 '+' 号键（不能按 '+' 分割成空串）
    if trimmed == "+" {
        return Some(KeyCombo::new(KeyCode::Char('+')));
    }

    let parts: Vec<&str> = trimmed.split('+').collect();
    let mut shift = false;
    let mut ctrl = false;
    let mut alt = false;

    for &mod_part in &parts[..parts.len() - 1] {
        match mod_part.trim().to_ascii_lowercase().as_str() {
            "shift" | "s" => shift = true,
            "ctrl" | "control" | "c" => ctrl = true,
            "alt" | "meta" | "m" => alt = true,
            _ => return None,
        }
    }

    let last = parts[parts.len() - 1].trim();
    let lower = last.to_ascii_lowercase();
    let code = match lower.as_str() {
        "space" => KeyCode::Char(' '),
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "enter" | "return" => KeyCode::Enter,
        "esc" | "escape" => KeyCode::Esc,
        "tab" => KeyCode::Tab,
        "backspace" | "bs" => KeyCode::Backspace,
        "delete" | "del" => KeyCode::Delete,
        "plus" => KeyCode::Char('+'),
        _ if lower.starts_with('f') && lower.len() <= 3 => {
            if let Ok(n) = lower[1..].parse::<u8>() {
                KeyCode::F(n)
            } else {
                return None;
            }
        }
        _ => {
            let mut chars = last.chars();
            let ch = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            let effective_ch = if shift && ch.is_ascii_alphabetic() {
                ch.to_ascii_uppercase()
            } else {
                ch
            };
            KeyCode::Char(effective_ch)
        }
    };

    Some(KeyCombo {
        code,
        shift,
        ctrl,
        alt,
    })
}

/// 解析动作字符串（如 "seek +5", "seek -60", "ab-loop", "reset", "help"）
pub fn parse_action(spec: &str) -> Option<PlayerAction> {
    let trimmed = spec.trim();
    let mut parts = trimmed.split_whitespace();
    let cmd = parts.next()?.to_ascii_lowercase();
    let arg = parts.next();

    match cmd.as_str() {
        "pause" | "toggle-pause" => Some(PlayerAction::TogglePause),
        "seek" => {
            let secs = arg?.trim_start_matches('+').parse::<i64>().ok()?;
            Some(PlayerAction::Seek(secs))
        }
        "volume" => {
            let raw = arg?;
            let val = if let Some(pct) = raw.strip_suffix('%') {
                pct.trim_start_matches('+').parse::<f32>().ok()? / 100.0
            } else {
                raw.trim_start_matches('+').parse::<f32>().ok()?
            };
            Some(PlayerAction::AdjustVolume(val))
        }
        "mute" | "toggle-mute" => Some(PlayerAction::ToggleMute),
        "cycle-mode" | "mode" => Some(PlayerAction::CycleRenderMode),
        "toggle-hwdec" => Some(PlayerAction::ToggleHwdec),
        "cycle-filter" | "filter" => Some(PlayerAction::CycleColorFilter),
        "lut-menu" | "luts" => Some(PlayerAction::ToggleLutMenu),
        "hue" => {
            let deg = arg?.trim_start_matches('+').parse::<i16>().ok()?;
            Some(PlayerAction::AdjustFilterHue(deg))
        }
        "rotate" => {
            let deg = arg
                .unwrap_or("+90")
                .trim_start_matches('+')
                .parse::<i16>()
                .ok()?;
            Some(PlayerAction::Rotate(deg))
        }
        "flip-h" | "mirror-h" => Some(PlayerAction::ToggleFlipH),
        "flip-v" | "mirror-v" => Some(PlayerAction::ToggleFlipV),
        "osd" | "stats" => Some(PlayerAction::ToggleOsd),
        "bottom-bar" | "bar" => Some(PlayerAction::ToggleBottomBar),
        "help" => Some(PlayerAction::ToggleHelp),
        "reset" => Some(PlayerAction::ResetState),
        "close" | "back" => Some(PlayerAction::BackOrClose),
        "playlist" | "toggle-playlist" => Some(PlayerAction::TogglePlaylist),
        "playlist-up" => Some(PlayerAction::PlaylistUp),
        "playlist-down" => Some(PlayerAction::PlaylistDown),
        "playlist-tab-prev" => Some(PlayerAction::PlaylistTabPrev),
        "playlist-tab-next" => Some(PlayerAction::PlaylistTabNext),
        "playlist-tab" => {
            let idx = arg?.parse::<usize>().ok()?;
            Some(PlayerAction::PlaylistTabSelect(idx.saturating_sub(1)))
        }
        "playlist-play" => Some(PlayerAction::PlaylistPlaySelected),
        "playlist-remove" => Some(PlayerAction::PlaylistRemoveSelected),
        "favorite" | "fav" => Some(PlayerAction::ToggleFavorite),
        "auto-next" => Some(PlayerAction::ToggleAutoNext),
        "next" => Some(PlayerAction::NextTrack),
        "prev" => Some(PlayerAction::PrevTrack),
        "ab-loop" => Some(PlayerAction::AbLoop),
        "goto-time" => Some(PlayerAction::GotoTime),
        "sub-toggle" | "subtitle" => Some(PlayerAction::ToggleSubtitles),
        "sub-menu" | "subtitles" => Some(PlayerAction::ToggleSubMenu),
        "sub-delay-earlier" => Some(PlayerAction::SubDelayEarlier),
        "sub-delay-later" => Some(PlayerAction::SubDelayLater),
        "sub-delay" => {
            let delta = arg?.trim_start_matches('+').parse::<f64>().ok()?;
            Some(PlayerAction::SubDelay(delta))
        }
        "speed" => {
            let raw = arg?;
            if let Some(exact) = raw.strip_prefix('=') {
                let v = exact.parse::<f32>().ok()?;
                Some(PlayerAction::SetSpeed(v.clamp(0.2, 4.0)))
            } else {
                let delta = raw.trim_start_matches('+').parse::<f32>().ok()?;
                Some(PlayerAction::AdjustSpeed(delta))
            }
        }
        "speed-up" => Some(PlayerAction::SpeedUp),
        "speed-down" => Some(PlayerAction::SpeedDown),
        "speed-reset" => Some(PlayerAction::SpeedReset),
        "quit" => Some(PlayerAction::Quit),
        "none" | "noop" => Some(PlayerAction::None),
        _ => None,
    }
}

/// 格式化动作为配置文件字符串
pub fn format_action(action: PlayerAction) -> String {
    match action {
        PlayerAction::TogglePause => "pause".to_string(),
        PlayerAction::Seek(s) if s >= 0 => format!("seek +{s}"),
        PlayerAction::Seek(s) => format!("seek {s}"),
        PlayerAction::AdjustVolume(v) if v >= 0.0 => format!("volume +{v:.2}"),
        PlayerAction::AdjustVolume(v) => format!("volume {v:.2}"),
        PlayerAction::ToggleMute => "mute".to_string(),
        PlayerAction::CycleRenderMode => "cycle-mode".to_string(),
        PlayerAction::ToggleHwdec => "toggle-hwdec".to_string(),
        PlayerAction::CycleColorFilter => "cycle-filter".to_string(),
        PlayerAction::ToggleLutMenu => "lut-menu".to_string(),
        PlayerAction::AdjustFilterHue(d) if d >= 0 => format!("hue +{d}"),
        PlayerAction::AdjustFilterHue(d) => format!("hue {d}"),
        PlayerAction::Rotate(0) => "rotate 0".to_string(),
        PlayerAction::Rotate(d) if d > 0 => format!("rotate +{d}"),
        PlayerAction::Rotate(d) => format!("rotate {d}"),
        PlayerAction::ToggleFlipH => "flip-h".to_string(),
        PlayerAction::ToggleFlipV => "flip-v".to_string(),
        PlayerAction::ToggleOsd => "osd".to_string(),
        PlayerAction::ToggleBottomBar => "bottom-bar".to_string(),
        PlayerAction::ToggleHelp => "help".to_string(),
        PlayerAction::ResetState => "reset".to_string(),
        PlayerAction::BackOrClose => "close".to_string(),
        PlayerAction::TogglePlaylist => "playlist".to_string(),
        PlayerAction::PlaylistUp => "playlist-up".to_string(),
        PlayerAction::PlaylistDown => "playlist-down".to_string(),
        PlayerAction::PlaylistTabPrev => "playlist-tab-prev".to_string(),
        PlayerAction::PlaylistTabNext => "playlist-tab-next".to_string(),
        PlayerAction::PlaylistTabSelect(i) => format!("playlist-tab {}", i + 1),
        PlayerAction::PlaylistPlaySelected => "playlist-play".to_string(),
        PlayerAction::PlaylistRemoveSelected => "playlist-remove".to_string(),
        PlayerAction::ToggleFavorite => "favorite".to_string(),
        PlayerAction::ToggleAutoNext => "auto-next".to_string(),
        PlayerAction::NextTrack => "next".to_string(),
        PlayerAction::PrevTrack => "prev".to_string(),
        PlayerAction::AbLoop => "ab-loop".to_string(),
        PlayerAction::GotoTime => "goto-time".to_string(),
        PlayerAction::AdjustSpeed(d) if d >= 0.0 => format!("speed +{d:.2}"),
        PlayerAction::AdjustSpeed(d) => format!("speed {d:.2}"),
        PlayerAction::SetSpeed(s) => format!("speed ={s:.2}"),
        PlayerAction::SpeedUp => "speed-up".to_string(),
        PlayerAction::SpeedDown => "speed-down".to_string(),
        PlayerAction::SpeedReset => "speed-reset".to_string(),
        PlayerAction::ToggleSubtitles => "sub-toggle".to_string(),
        PlayerAction::ToggleSubMenu => "sub-menu".to_string(),
        PlayerAction::SubDelay(d) if d >= 0.0 => format!("sub-delay +{d:.2}"),
        PlayerAction::SubDelay(d) => format!("sub-delay {d:.2}"),
        PlayerAction::SubDelayEarlier => "sub-delay-earlier".to_string(),
        PlayerAction::SubDelayLater => "sub-delay-later".to_string(),
        PlayerAction::Quit => "quit".to_string(),
        PlayerAction::None => "none".to_string(),
    }
}

/// 动作的双语帮助说明（用于动态生成 `?` 帮助浮层）
pub fn describe_action(action: PlayerAction, lang: Lang) -> String {
    let zh = lang == Lang::ZhCn;
    match action {
        PlayerAction::TogglePause => {
            if zh { "暂停 / 恢复播放" } else { "Pause / Resume" }.to_string()
        }
        PlayerAction::Seek(s) if s > 0 => {
            if zh { format!("快进 {s} 秒") } else { format!("Seek forward {s}s") }
        }
        PlayerAction::Seek(s) => {
            if zh {
                format!("快退 {} 秒", s.abs())
            } else {
                format!("Seek backward {}s", s.abs())
            }
        }
        PlayerAction::AdjustVolume(v) if v > 0.0 => {
            let pct = (v * 100.0).round() as i32;
            if zh { format!("音量 +{pct}%") } else { format!("Volume +{pct}%") }
        }
        PlayerAction::AdjustVolume(v) => {
            let pct = (v.abs() * 100.0).round() as i32;
            if zh { format!("音量 -{pct}%") } else { format!("Volume -{pct}%") }
        }
        PlayerAction::ToggleMute => {
            if zh { "静音 / 取消静音" } else { "Mute / Unmute" }.to_string()
        }
        PlayerAction::CycleRenderMode => {
            if zh { "切换渲染模式" } else { "Cycle render mode" }.to_string()
        }
        PlayerAction::ToggleHwdec => {
            if zh { "切换硬件解码 / CPU 软解" } else { "Toggle H/W or S/W decode" }.to_string()
        }
        PlayerAction::CycleColorFilter => {
            if zh { "切换 3D LUT 色彩风格" } else { "Cycle 3D LUT filter" }.to_string()
        }
        PlayerAction::ToggleLutMenu => {
            if zh { "打开 / 关闭 LUT 列表菜单" } else { "Open / Close LUT menu" }.to_string()
        }
        PlayerAction::AdjustFilterHue(d) if d > 0 => {
            if zh { format!("自定义色相 +{d}°") } else { format!("Custom hue +{d}°") }
        }
        PlayerAction::AdjustFilterHue(d) => {
            if zh { format!("自定义色相 {d}°") } else { format!("Custom hue {d}°") }
        }
        PlayerAction::Rotate(0) => {
            if zh { "重置画面方向为 0°" } else { "Reset rotation to 0°" }.to_string()
        }
        PlayerAction::Rotate(d) if d > 0 => {
            if zh { format!("顺时针旋转画面 +{d}°") } else { format!("Rotate +{d}° CW") }
        }
        PlayerAction::Rotate(d) => {
            if zh { format!("逆时针旋转画面 {d}°") } else { format!("Rotate {d}° CCW") }
        }
        PlayerAction::ToggleFlipH => {
            if zh { "水平镜像翻转" } else { "Flip horizontal" }.to_string()
        }
        PlayerAction::ToggleFlipV => {
            if zh { "垂直翻转" } else { "Flip vertical" }.to_string()
        }
        PlayerAction::ToggleOsd => {
            if zh { "显示 / 隐藏左上角诊断面板" } else { "Toggle stats overlay" }.to_string()
        }
        PlayerAction::ToggleBottomBar => {
            if zh { "显示 / 隐藏底部进度控制条" } else { "Toggle bottom bar" }.to_string()
        }
        PlayerAction::ToggleHelp => {
            if zh { "打开 / 关闭快捷键帮助" } else { "Toggle keybindings help" }.to_string()
        }
        PlayerAction::ResetState => {
            if zh { "一键重置默认状态" } else { "Reset playback state" }.to_string()
        }
        PlayerAction::BackOrClose => {
            if zh { "分层关闭当前浮层" } else { "Close active overlay" }.to_string()
        }
        PlayerAction::TogglePlaylist => {
            if zh { "开关右侧播放列表" } else { "Toggle playlist sidebar" }.to_string()
        }
        PlayerAction::PlaylistUp => {
            if zh { "列表光标上移" } else { "Playlist cursor up" }.to_string()
        }
        PlayerAction::PlaylistDown => {
            if zh { "列表光标下移" } else { "Playlist cursor down" }.to_string()
        }
        PlayerAction::PlaylistTabPrev => {
            if zh { "列表上一栏 Tab" } else { "Playlist previous tab" }.to_string()
        }
        PlayerAction::PlaylistTabNext => {
            if zh { "列表下一栏 Tab" } else { "Playlist next tab" }.to_string()
        }
        PlayerAction::PlaylistTabSelect(i) => {
            if zh {
                format!("列表直达第 {} 栏", i + 1)
            } else {
                format!("Playlist tab {}", i + 1)
            }
        }
        PlayerAction::PlaylistPlaySelected => {
            if zh { "播放列表选中视频" } else { "Play selected item" }.to_string()
        }
        PlayerAction::PlaylistRemoveSelected => {
            if zh { "从列表/收藏移除" } else { "Remove from list/favs" }.to_string()
        }
        PlayerAction::ToggleFavorite => {
            if zh { "收藏 / 取消收藏" } else { "Toggle favorite" }.to_string()
        }
        PlayerAction::ToggleAutoNext => {
            if zh { "开关自动连播" } else { "Cycle loop mode" }.to_string()
        }
        PlayerAction::NextTrack => {
            if zh { "下一集" } else { "Next track" }.to_string()
        }
        PlayerAction::PrevTrack => {
            if zh { "上一集" } else { "Previous track" }.to_string()
        }
        PlayerAction::AbLoop => {
            if zh {
                "A-B 片段循环 (设A / 设B / 清除)"
            } else {
                "A-B loop (Set A / Set B / Clear)"
            }
            .to_string()
        }
        PlayerAction::GotoTime => {
            if zh {
                "输入时间精确跳转 (如 12:34)"
            } else {
                "Go to time (e.g. 12:34)"
            }
            .to_string()
        }
        PlayerAction::AdjustSpeed(d) if d >= 0.0 => {
            if zh { format!("播放倍速 +{d:.2}x") } else { format!("Speed +{d:.2}x") }
        }
        PlayerAction::AdjustSpeed(d) => {
            if zh { format!("播放倍速 {d:.2}x") } else { format!("Speed {d:.2}x") }
        }
        PlayerAction::SetSpeed(s) => {
            if zh { format!("直接设为 {s:.2}x 倍速") } else { format!("Set speed {s:.2}x") }
        }
        PlayerAction::SpeedUp => {
            if zh { "播放加速 (按默认步进)" } else { "Speed up (step)" }.to_string()
        }
        PlayerAction::SpeedDown => {
            if zh { "播放减速 (按默认步进)" } else { "Speed down (step)" }.to_string()
        }
        PlayerAction::SpeedReset => {
            if zh { "重置 1.0x 倍速" } else { "Reset speed to 1.0x" }.to_string()
        }
        PlayerAction::ToggleSubtitles => {
            if zh { "显示 / 隐藏外挂字幕" } else { "Toggle subtitles" }.to_string()
        }
        PlayerAction::ToggleSubMenu => {
            if zh { "打开 / 关闭字幕轨道菜单" } else { "Open / Close subtitle menu" }.to_string()
        }
        PlayerAction::SubDelay(d) if d >= 0.0 => {
            if zh { format!("字幕延迟 +{d:.2}s") } else { format!("Subtitle delay +{d:.2}s") }
        }
        PlayerAction::SubDelay(d) => {
            if zh {
                format!("字幕提前 {:.2}s", d.abs())
            } else {
                format!("Subtitle earlier {:.2}s", d.abs())
            }
        }
        PlayerAction::SubDelayEarlier => {
            if zh { "字幕提前 (按默认步进)" } else { "Subtitle earlier (step)" }.to_string()
        }
        PlayerAction::SubDelayLater => {
            if zh { "字幕延迟 (按默认步进)" } else { "Subtitle delay (step)" }.to_string()
        }
        PlayerAction::Quit => {
            if zh { "退出播放器" } else { "Quit player" }.to_string()
        }
        PlayerAction::None => {
            if zh { "无动作" } else { "None" }.to_string()
        }
    }
}

/// 可配置的键位映射表
#[derive(Debug, Clone, PartialEq)]
pub struct KeyMap {
    pub bindings: Vec<(KeyCombo, PlayerAction)>,
}

impl Default for KeyMap {
    fn default() -> Self {
        use KeyCode::*;
        let bindings = vec![
            (KeyCombo::with_ctrl(Char('c')), PlayerAction::Quit),
            (KeyCombo::new(Char('q')), PlayerAction::Quit),
            (KeyCombo::new(Esc), PlayerAction::BackOrClose),
            (KeyCombo::new(Char(' ')), PlayerAction::TogglePause),
            // 方向键：视频进度（默认 ±5s / ±60s，可通过 config.toml 自定义）
            (KeyCombo::with_shift(Right), PlayerAction::PlaylistTabNext),
            (KeyCombo::with_shift(Left), PlayerAction::PlaylistTabPrev),
            (KeyCombo::with_shift(Up), PlayerAction::PlaylistUp),
            (KeyCombo::with_shift(Down), PlayerAction::PlaylistDown),
            (KeyCombo::new(Right), PlayerAction::Seek(5)),
            (KeyCombo::new(Left), PlayerAction::Seek(-5)),
            (KeyCombo::new(Up), PlayerAction::Seek(60)),
            (KeyCombo::new(Down), PlayerAction::Seek(-60)),
            // 播放列表控制
            (KeyCombo::new(Char('p')), PlayerAction::TogglePlaylist),
            (KeyCombo::new(Char('k')), PlayerAction::PlaylistUp),
            (KeyCombo::new(Char('j')), PlayerAction::PlaylistDown),
            (KeyCombo::new(Char('1')), PlayerAction::PlaylistTabSelect(0)),
            (KeyCombo::new(Char('2')), PlayerAction::PlaylistTabSelect(1)),
            (KeyCombo::new(Char('3')), PlayerAction::PlaylistTabSelect(2)),
            (KeyCombo::new(Enter), PlayerAction::PlaylistPlaySelected),
            (KeyCombo::new(Delete), PlayerAction::PlaylistRemoveSelected),
            (
                KeyCombo::new(Backspace),
                PlayerAction::PlaylistRemoveSelected,
            ),
            (KeyCombo::new(Char('f')), PlayerAction::ToggleFavorite),
            (KeyCombo::new(Char('a')), PlayerAction::ToggleAutoNext),
            (KeyCombo::new(Char('>')), PlayerAction::NextTrack),
            (KeyCombo::new(Char('.')), PlayerAction::NextTrack),
            (KeyCombo::new(Char('<')), PlayerAction::PrevTrack),
            (KeyCombo::new(Char(',')), PlayerAction::PrevTrack),
            // 音量与静音
            (KeyCombo::new(Char('+')), PlayerAction::AdjustVolume(0.05)),
            (KeyCombo::new(Char('=')), PlayerAction::AdjustVolume(0.05)),
            (KeyCombo::new(Char('0')), PlayerAction::AdjustVolume(0.05)),
            (KeyCombo::new(Char('-')), PlayerAction::AdjustVolume(-0.05)),
            (KeyCombo::new(Char('_')), PlayerAction::AdjustVolume(-0.05)),
            (KeyCombo::new(Char('9')), PlayerAction::AdjustVolume(-0.05)),
            (KeyCombo::new(Char('x')), PlayerAction::ToggleMute),
            // 画面、滤镜、OSD、重置与帮助
            (KeyCombo::new(Char('m')), PlayerAction::CycleRenderMode),
            (KeyCombo::new(Char('h')), PlayerAction::ToggleHwdec),
            (KeyCombo::new(Char('c')), PlayerAction::CycleColorFilter),
            (KeyCombo::new(Char('C')), PlayerAction::ToggleLutMenu),
            (KeyCombo::new(Char('r')), PlayerAction::Rotate(90)),
            (KeyCombo::new(Char('M')), PlayerAction::ToggleFlipH),
            (KeyCombo::new(Char('V')), PlayerAction::ToggleFlipV),
            (KeyCombo::new(Char('{')), PlayerAction::AdjustFilterHue(-10)),
            (KeyCombo::new(Char('}')), PlayerAction::AdjustFilterHue(10)),
            (KeyCombo::new(Char('o')), PlayerAction::ToggleOsd),
            (KeyCombo::new(Tab), PlayerAction::ToggleBottomBar),
            (KeyCombo::new(Char('R')), PlayerAction::ResetState),
            (KeyCombo::new(Char('?')), PlayerAction::ToggleHelp),
            (KeyCombo::new(F(1)), PlayerAction::ToggleHelp),
            // 释放出来的 l 与 [/] 留给 A-B 循环与倍速（默认步进 ±0.10x）
            (KeyCombo::new(Char('l')), PlayerAction::AbLoop),
            (KeyCombo::new(Char('g')), PlayerAction::GotoTime),
            (KeyCombo::new(Char('[')), PlayerAction::SpeedDown),
            (KeyCombo::new(Char(']')), PlayerAction::SpeedUp),
            (KeyCombo::new(Char('s')), PlayerAction::ToggleSubtitles),
            (KeyCombo::new(Char('S')), PlayerAction::ToggleSubMenu),
            (KeyCombo::new(Char('z')), PlayerAction::SubDelayEarlier),
            (KeyCombo::new(Char('Z')), PlayerAction::SubDelayLater),
        ];
        Self { bindings }
    }
}

impl KeyMap {
    /// 覆盖或新增单条按键绑定
    pub fn set_binding(&mut self, combo: KeyCombo, action: PlayerAction) {
        if let Some(pos) = self.bindings.iter().position(|(k, _)| *k == combo) {
            self.bindings[pos].1 = action;
        } else {
            self.bindings.push((combo, action));
        }
    }

    /// 检测核心动作（退出 / 暂停）是否被完全覆盖导致无键可用
    pub fn check_core_bindings(&self) -> Vec<String> {
        let mut warnings = Vec::new();
        let has_quit = self.bindings.iter().any(|(_, a)| *a == PlayerAction::Quit);
        if !has_quit {
            warnings.push("核心动作 \"quit\" (退出) 未绑定任何按键".to_string());
        }
        let has_pause = self
            .bindings
            .iter()
            .any(|(_, a)| *a == PlayerAction::TogglePause);
        if !has_pause {
            warnings.push("核心动作 \"pause\" (暂停) 未绑定任何按键".to_string());
        }
        warnings
    }

    /// 将终端按键事件映射为动作
    pub fn resolve(&self, key: KeyEvent) -> PlayerAction {
        for (combo, action) in &self.bindings {
            if combo.matches(key) {
                return *action;
            }
        }
        PlayerAction::None
    }

    /// 按动作去重聚合生成动态帮助清单（反映当前生效的配置文件）
    pub fn help_rows(&self, lang: Lang) -> Vec<(String, String)> {
        let mut rows: Vec<(String, PlayerAction)> = Vec::new();
        for (combo, action) in &self.bindings {
            if *action == PlayerAction::None || *combo == KeyCombo::with_ctrl(KeyCode::Char('c')) {
                continue;
            }
            let key_label = combo.format_name();
            if let Some((_, _)) = rows.iter().find(|(_, a)| *a == *action) {
                if let Some(entry) = rows.iter_mut().find(|(_, a)| *a == *action) {
                    if entry.0.len() < 18 {
                        entry.0.push_str(" / ");
                        entry.0.push_str(&key_label);
                    }
                }
            } else {
                rows.push((key_label, *action));
            }
        }
        rows.into_iter()
            .map(|(k, a)| (k, describe_action(a, lang)))
            .collect()
    }
}

/// 拖放 / Bracketed Paste 解析出的媒体与字幕路径
#[derive(Debug, Default, Clone)]
pub struct DroppedItems {
    pub media_paths: Vec<std::path::PathBuf>,
    pub subtitle_paths: Vec<std::path::PathBuf>,
}

/// 非阻塞轮询并排空当前所有待处理按键与文件拖入事件，防止事件积压卡死
pub fn drain_actions(
    initial_timeout: Duration,
    keymap: &KeyMap,
) -> Result<(Vec<PlayerAction>, DroppedItems)> {
    let mut actions = Vec::new();
    let mut dropped = DroppedItems::default();

    if !event::poll(initial_timeout)? {
        return Ok((actions, dropped));
    }

    while event::poll(Duration::ZERO)? {
        match event::read()? {
            Event::Key(key_event) => {
                let action = keymap.resolve(key_event);
                if action != PlayerAction::None {
                    actions.push(action);
                }
            }
            Event::Paste(text) => {
                let (media, subs) = crate::tui::settings::parse_dropped_paths(&text);
                dropped.media_paths.extend(media);
                dropped.subtitle_paths.extend(subs);
            }
            _ => {}
        }
    }

    Ok((actions, dropped))
}

/// 非阻塞排空原始按键与粘贴文本事件（用于时间/字幕路径输入弹窗）
pub fn drain_raw_inputs(initial_timeout: Duration) -> Result<(Vec<KeyEvent>, Vec<String>)> {
    let mut keys = Vec::new();
    let mut pastes = Vec::new();
    if !event::poll(initial_timeout)? {
        return Ok((keys, pastes));
    }
    while event::poll(Duration::ZERO)? {
        match event::read()? {
            Event::Key(k) => keys.push(k),
            Event::Paste(text) => pastes.push(text),
            _ => {}
        }
    }
    Ok((keys, pastes))
}

/// 非阻塞排空原始按键事件（用于列表选择等状态）
pub fn drain_raw_keys(initial_timeout: Duration) -> Result<Vec<KeyEvent>> {
    Ok(drain_raw_inputs(initial_timeout)?.0)
}

/// 解析用户输入的时间字符串，支持秒数（`90` / `90.5`）、`MM:SS`、`HH:MM:SS`
pub fn parse_time_input(input: &str) -> Option<f64> {
    let s = input.trim();
    if s.is_empty() {
        return None;
    }
    let parts: Vec<&str> = s.split(':').collect();
    match parts.len() {
        1 => parts[0]
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v >= 0.0),
        2 => {
            let m = parts[0].parse::<u64>().ok()?;
            let sec = parts[1].parse::<f64>().ok()?;
            if sec < 0.0 || sec >= 60.0 {
                return None;
            }
            Some((m as f64) * 60.0 + sec)
        }
        3 => {
            let h = parts[0].parse::<u64>().ok()?;
            let m = parts[1].parse::<u64>().ok()?;
            let sec = parts[2].parse::<f64>().ok()?;
            if m >= 60 || sec < 0.0 || sec >= 60.0 {
                return None;
            }
            Some((h as f64) * 3600.0 + (m as f64) * 60.0 + sec)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_key_and_action_roundtrip() {
        let combo = parse_key_combo("shift+right").unwrap();
        assert_eq!(combo.code, KeyCode::Right);
        assert!(combo.shift);

        let seek = parse_action("seek +15").unwrap();
        assert_eq!(seek, PlayerAction::Seek(15));
        assert_eq!(format_action(seek), "seek +15");

        let back = parse_action("seek -3").unwrap();
        assert_eq!(back, PlayerAction::Seek(-3));
        assert_eq!(format_action(back), "seek -3");

        let hw = parse_action("toggle-hwdec").unwrap();
        assert_eq!(hw, PlayerAction::ToggleHwdec);
        assert_eq!(format_action(hw), "toggle-hwdec");

        assert_eq!(parse_time_input("90"), Some(90.0));
        assert_eq!(parse_time_input("12:34"), Some(754.0));
        assert_eq!(parse_time_input("01:02:03"), Some(3723.0));
        assert_eq!(parse_time_input("12:65"), None);
        assert_eq!(parse_time_input(""), None);
    }

    #[test]
    fn test_default_keymap_frees_l_and_brackets() {
        let km = KeyMap::default();
        assert_eq!(
            km.resolve(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE)),
            PlayerAction::AbLoop
        );
        assert_eq!(
            km.resolve(KeyEvent::new(KeyCode::Char('['), KeyModifiers::NONE)),
            PlayerAction::SpeedDown
        );
        assert_eq!(
            km.resolve(KeyEvent::new(KeyCode::Char(']'), KeyModifiers::NONE)),
            PlayerAction::SpeedUp
        );
        assert_eq!(
            km.resolve(KeyEvent::new(KeyCode::Char('R'), KeyModifiers::SHIFT)),
            PlayerAction::ResetState
        );
        assert_eq!(
            km.resolve(KeyEvent::new(KeyCode::Char('?'), KeyModifiers::SHIFT)),
            PlayerAction::ToggleHelp
        );
    }
}
