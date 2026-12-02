// 轻量零依赖国际化（i18n）模块：支持系统语言自动探测与 config.toml 手动切换

/// 运行时生效的界面语言
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lang {
    #[default]
    ZhCn,
    EnUs,
}

impl Lang {
    /// 按环境变量 LC_ALL -> LC_MESSAGES -> LANG 探测系统语言；包含 `zh` 时使用简体中文，其余使用英文
    pub fn from_env() -> Self {
        for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Ok(val) = std::env::var(var) {
                let trimmed = val.trim();
                if !trimmed.is_empty() && trimmed != "C" && trimmed != "POSIX" {
                    return Self::from_locale_str(trimmed);
                }
            }
        }
        Self::EnUs
    }

    pub fn from_locale_str(locale: &str) -> Self {
        let lower = locale.trim().to_ascii_lowercase();
        if lower.starts_with("zh") {
            Self::ZhCn
        } else {
            Self::EnUs
        }
    }
}

/// 持久化在 config.toml 中的语言配置项
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LanguageMode {
    #[default]
    Auto,
    ZhCn,
    EnUs,
}

impl LanguageMode {
    pub fn resolve(self) -> Lang {
        match self {
            Self::Auto => Lang::from_env(),
            Self::ZhCn => Lang::ZhCn,
            Self::EnUs => Lang::EnUs,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::ZhCn => "zh-cn",
            Self::EnUs => "en",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" | "system" => Some(Self::Auto),
            "zh" | "zh-cn" | "zh_cn" | "cn" | "chinese" => Some(Self::ZhCn),
            "en" | "en-us" | "en_us" | "english" => Some(Self::EnUs),
            _ => None,
        }
    }

    #[allow(dead_code)]
    pub fn display_name(self, ui_lang: Lang) -> &'static str {
        match (self, ui_lang) {
            (Self::Auto, Lang::ZhCn) => "Auto (跟随系统)",
            (Self::Auto, Lang::EnUs) => "Auto (System)",
            (Self::ZhCn, _) => "简体中文",
            (Self::EnUs, _) => "English",
        }
    }

    #[allow(dead_code)]
    pub fn cycle(self, forward: bool) -> Self {
        let order = [Self::Auto, Self::ZhCn, Self::EnUs];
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

/// 语义化双语文本访问器（所有文案均按完整句子+命名参数组织，不做半截拼接）
#[derive(Debug, Clone, Copy)]
pub struct I18n(pub Lang);

impl I18n {
    pub fn is_zh(self) -> bool {
        self.0 == Lang::ZhCn
    }

    // --- 字幕菜单与状态提示 ---
    pub fn sub_menu_off_item(self) -> &'static str {
        if self.is_zh() { "关闭字幕 (Off)" } else { "Subtitles Off" }
    }

    pub fn sub_menu_input_item(self) -> &'static str {
        if self.is_zh() {
            "输入 / 拖入字幕路径..."
        } else {
            "Enter / Drop Subtitle Path..."
        }
    }

    pub fn sub_menu_title(self, count: usize) -> String {
        if self.is_zh() {
            format!("[SUB] 外挂字幕轨道列表 ({count} 项)")
        } else {
            format!("[SUB] Subtitle Tracks ({count})")
        }
    }

    pub fn sub_menu_hint(self) -> &'static str {
        if self.is_zh() {
            "Up/Down(j/k) 选择  Enter 加载  Esc/S 关闭"
        } else {
            "Up/Down(j/k) Select  Enter Load  Esc/S Close"
        }
    }

    pub fn sub_loaded_notice(self, name: &str, count: usize) -> String {
        if self.is_zh() {
            format!("[SUB] {name} ({count} 条)")
        } else {
            format!("[SUB] {name} ({count} cues)")
        }
    }

    pub fn sub_disabled_notice(self) -> &'static str {
        if self.is_zh() { "[SUB] 字幕: 关闭" } else { "[SUB] Subtitles: Off" }
    }

    pub fn sub_none_detected(self) -> &'static str {
        if self.is_zh() {
            "[SUB] 未检测到同目录 .srt 字幕"
        } else {
            "[SUB] No matching .srt subtitle found"
        }
    }

    pub fn sub_delay_notice(self, secs: f64, ms: i64) -> String {
        if self.is_zh() {
            format!("[SUB] 字幕延迟: {secs:+.2}s ({ms:+}ms)")
        } else {
            format!("[SUB] Subtitle delay: {secs:+.2}s ({ms:+}ms)")
        }
    }

    pub fn sub_drop_cancelled(self) -> &'static str {
        if self.is_zh() {
            "[SUB] 已取消加载拖入字幕"
        } else {
            "[SUB] Cancelled dropped subtitle"
        }
    }

    pub fn sub_enter_valid_path(self) -> &'static str {
        if self.is_zh() {
            "[SUB] 请输入有效的字幕文件路径"
        } else {
            "[SUB] Please enter a valid subtitle path"
        }
    }

    pub fn sub_err_not_found(self, path: &str) -> String {
        if self.is_zh() {
            format!("[SUB] 找不到字幕文件: {path}")
        } else {
            format!("[SUB] Subtitle file not found: {path}")
        }
    }

    pub fn sub_err_unsupported_ext(self) -> &'static str {
        if self.is_zh() {
            "[SUB] 当前仅支持 .srt 字幕文件"
        } else {
            "[SUB] Only .srt subtitle files are supported"
        }
    }

    pub fn sub_err_not_utf8(self) -> &'static str {
        if self.is_zh() {
            "[SUB] 字幕非 UTF-8 编码，暂不支持"
        } else {
            "[SUB] Subtitle is not valid UTF-8"
        }
    }

    pub fn sub_err_read(self, detail: &str) -> String {
        if self.is_zh() {
            format!("[SUB] 字幕读取失败: {detail}")
        } else {
            format!("[SUB] Failed to read subtitle: {detail}")
        }
    }

    // --- 底部输入与确认条 ---
    pub fn osd_sub_path_prompt(self) -> &'static str {
        if self.is_zh() { "加载字幕路径" } else { "Subtitle path" }
    }

    pub fn osd_sub_path_hint(self) -> &'static str {
        if self.is_zh() {
            "[支持拖入/粘贴 | Enter 确认 / Esc 取消]"
        } else {
            "[Drop/Paste | Enter Load / Esc Cancel]"
        }
    }

    pub fn osd_sub_confirm_prompt(self) -> &'static str {
        if self.is_zh() { "检测到外挂字幕:" } else { "Subtitle dropped:" }
    }

    pub fn osd_sub_confirm_hint(self) -> &'static str {
        if self.is_zh() {
            "[Enter/y 加载 | Esc/n 取消]"
        } else {
            "[Enter/y Load | Esc/n Cancel]"
        }
    }

    pub fn osd_goto_prompt(self) -> &'static str {
        if self.is_zh() { "跳转至时间" } else { "Go to time" }
    }

    pub fn osd_goto_meta(self, total: &str) -> String {
        if self.is_zh() {
            format!("(MM:SS / HH:MM:SS / 秒, 总长 {total}):")
        } else {
            format!("(MM:SS / HH:MM:SS / sec, total {total}):")
        }
    }

    pub fn osd_goto_hint(self) -> &'static str {
        if self.is_zh() {
            "[Enter 确认 / Esc 取消]"
        } else {
            "[Enter Confirm / Esc Cancel]"
        }
    }

    // --- OSD 诊断、浮层与杂项 ---
    pub fn osd_muted_tag(self) -> &'static str {
        if self.is_zh() { "[静音]" } else { "[MUTED]" }
    }

    pub fn osd_orig_filter(self) -> &'static str {
        if self.is_zh() { "原画" } else { "Original" }
    }

    pub fn osd_help_title(self) -> &'static str {
        if self.is_zh() {
            "[KEYS] vtplay 快捷键速查 (由 config.toml 动态生成)"
        } else {
            "[KEYS] vtplay Keybindings (from config.toml)"
        }
    }

    pub fn osd_help_hint(self) -> &'static str {
        if self.is_zh() {
            "按 ? / F1 / Esc 关闭此帮助浮层"
        } else {
            "Press ? / F1 / Esc to close help"
        }
    }

    pub fn lut_menu_title(self, count: usize) -> String {
        if self.is_zh() {
            format!("[LUT] 色彩滤镜 / 外部 .cube 列表 ({count} 项)")
        } else {
            format!("[LUT] Color Filters / .cube LUTs ({count})")
        }
    }

    pub fn lut_menu_hint(self) -> &'static str {
        if self.is_zh() {
            "Up/Down(j/k) 选择  Enter 应用  Esc/C 关闭"
        } else {
            "Up/Down(j/k) Select  Enter Apply  Esc/C Close"
        }
    }

    pub fn notice_lut_failed(self) -> &'static str {
        if self.is_zh() {
            "外部 .cube LUT 加载失败"
        } else {
            "Failed to load .cube LUT"
        }
    }

    pub fn notice_lut_default_failed(self) -> &'static str {
        if self.is_zh() {
            "外部 .cube LUT 加载失败，已使用默认预设"
        } else {
            "Failed to load .cube LUT, using default"
        }
    }

    pub fn notice_invalid_time(self) -> &'static str {
        if self.is_zh() {
            "时间格式无效 (示例: 12:34 或 90)"
        } else {
            "Invalid time format (e.g. 12:34 or 90)"
        }
    }

    pub fn notice_drop_one(self) -> &'static str {
        if self.is_zh() {
            "[LIST] 已拖入播放队列 (+1)"
        } else {
            "[LIST] Added dropped item to queue (+1)"
        }
    }

    pub fn notice_drop_many(self) -> &'static str {
        if self.is_zh() {
            "[LIST] 已批量拖入播放队列"
        } else {
            "[LIST] Added dropped items to queue"
        }
    }

    pub fn notice_playlist_toggled(self, visible: bool) -> &'static str {
        match (visible, self.is_zh()) {
            (true, true) => "[LIST] 播放列表已打开",
            (false, true) => "[LIST] 播放列表已关闭",
            (true, false) => "[LIST] Playlist opened",
            (false, false) => "[LIST] Playlist closed",
        }
    }

    pub fn notice_rotation(self, label: &str) -> String {
        if self.is_zh() {
            format!("[ROT] 方向: {label}")
        } else {
            format!("[ROT] Orientation: {label}")
        }
    }

    pub fn notice_ab_need_b_gt_a(self) -> &'static str {
        if self.is_zh() {
            "[!] B 点时间需大于 A 点"
        } else {
            "[!] Point B must be after Point A"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_locale_detection_and_mode_parsing() {
        assert_eq!(Lang::from_locale_str("zh_CN.UTF-8"), Lang::ZhCn);
        assert_eq!(Lang::from_locale_str("zh-TW"), Lang::ZhCn);
        assert_eq!(Lang::from_locale_str("en_US.UTF-8"), Lang::EnUs);
        assert_eq!(Lang::from_locale_str("ja_JP.UTF-8"), Lang::EnUs);

        assert_eq!(LanguageMode::from_str("auto"), Some(LanguageMode::Auto));
        assert_eq!(LanguageMode::from_str("zh-cn"), Some(LanguageMode::ZhCn));
        assert_eq!(LanguageMode::from_str("en"), Some(LanguageMode::EnUs));
        assert_eq!(LanguageMode::from_str("unknown"), None);
    }

    #[test]
    fn test_bilingual_messages_non_empty() {
        let zh = I18n(Lang::ZhCn);
        let en = I18n(Lang::EnUs);
        assert!(zh.sub_loaded_notice("a.srt", 10).contains("10 条"));
        assert!(en.sub_loaded_notice("a.srt", 10).contains("10 cues"));
        assert_ne!(zh.osd_help_title(), en.osd_help_title());
    }
}
