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

    // --- 播放列表侧边栏 ---
    pub fn pl_tab_queue(self) -> &'static str {
        if self.is_zh() { "1.列表" } else { "1.Queue" }
    }

    pub fn pl_tab_history(self) -> &'static str {
        if self.is_zh() { "2.历史" } else { "2.History" }
    }

    pub fn pl_tab_favorites(self) -> &'static str {
        if self.is_zh() { "3.收藏" } else { "3.Favs" }
    }

    pub fn pl_fav_badge(self, is_fav: bool) -> &'static str {
        match (is_fav, self.is_zh()) {
            (true, true) => "*已收藏",
            (false, true) => "-收藏(f)",
            (true, false) => "*Fav",
            (false, false) => "-Fav(f)",
        }
    }

    pub fn pl_empty_queue(self) -> &'static str {
        if self.is_zh() { " (当前列表为空)" } else { " (Queue is empty)" }
    }

    pub fn pl_empty_history(self) -> &'static str {
        if self.is_zh() { " (暂无历史记录)" } else { " (No history)" }
    }

    pub fn pl_empty_favs(self) -> &'static str {
        if self.is_zh() {
            " (按 f 收藏当前视频)"
        } else {
            " (Press f to favorite)"
        }
    }

    pub fn pl_help_line1(self) -> &'static str {
        if self.is_zh() {
            " Shift+Up/Dn/jk:选  Shift+L/R/1-3:栏"
        } else {
            " Shift+Up/Dn/jk:Nav  Shift+L/R/1-3:Tab"
        }
    }

    pub fn pl_help_line2(self) -> &'static str {
        if self.is_zh() {
            " Enter:播  Del:删  a:连播  f:藏  p:关"
        } else {
            " Enter:Play Del:Del a:Loop f:Fav p:Hide"
        }
    }

    // --- 启动器界面 ---
    pub fn launcher_subtitle(self) -> &'static str {
        if self.is_zh() {
            "终端媒体播放器"
        } else {
            "Terminal Media Player"
        }
    }

    pub fn launcher_main_menu_title(self) -> &'static str {
        if self.is_zh() { "主菜单" } else { "Main Menu" }
    }

    pub fn launcher_main_options(self) -> [(&'static str, &'static str); 5] {
        if self.is_zh() {
            [
                ("[1] 播放网络流媒体", "HTTP / HTTPS / RTSP / RTMP 直链"),
                ("[2] 浏览本地媒体文件", "目录选片与待播队列管理"),
                ("[3] 最近播放历史记录", "断点续播与历史管理"),
                ("[4] 播放器设置与配置", "连播 / 渲染模式 / 音量 / config.toml"),
                ("[5] 退出播放器", "退出 vtplay"),
            ]
        } else {
            [
                ("[1] Play Network Stream", "HTTP / HTTPS / RTSP / RTMP URL"),
                ("[2] Browse Local Media", "Directory browser & queue"),
                ("[3] Playback History", "Resume & history management"),
                ("[4] Settings & Config", "Loop / Render / Volume / config.toml"),
                ("[5] Quit", "Exit vtplay"),
            ]
        }
    }

    pub fn launcher_on_off(self, on: bool) -> &'static str {
        match (on, self.is_zh()) {
            (true, true) => "开启",
            (false, true) => "关闭",
            (true, false) => "On",
            (false, false) => "Off",
        }
    }

    pub fn launcher_main_footer_loop(self) -> &'static str {
        if self.is_zh() { "[a] 连播: " } else { "[a] Loop: " }
    }

    pub fn launcher_main_footer_scan(self) -> &'static str {
        if self.is_zh() {
            "   [s] 自动扫同目录: "
        } else {
            "   [s] Auto-scan dir: "
        }
    }

    pub fn launcher_main_footer_keys(self) -> &'static str {
        if self.is_zh() {
            "[↑/↓ j/k] 选择   [Enter] 确认   [1-5] 直达   [q/Esc] 退出"
        } else {
            "[↑/↓ j/k] Select   [Enter] Open   [1-5] Jump   [q/Esc] Quit"
        }
    }

    pub fn launcher_net_title(self) -> &'static str {
        if self.is_zh() {
            "播放网络流媒体"
        } else {
            "Play Network Stream"
        }
    }

    pub fn launcher_net_prompt(self) -> &'static str {
        if self.is_zh() {
            "支持 HTTP / HTTPS / RTSP / RTMP 直链，按 Enter 开播："
        } else {
            "Enter HTTP / HTTPS / RTSP / RTMP URL and press Enter:"
        }
    }

    pub fn launcher_net_err_prefix(self) -> &'static str {
        if self.is_zh() { "错误: " } else { "Error: " }
    }

    pub fn launcher_net_keys(self) -> &'static str {
        if self.is_zh() {
            "[Enter] 确认播放   [Ctrl+U] 清空   [Esc] 返回主菜单"
        } else {
            "[Enter] Play   [Ctrl+U] Clear   [Esc] Back"
        }
    }

    pub fn launcher_browser_header(self) -> &'static str {
        if self.is_zh() {
            "本地媒体浏览器  "
        } else {
            "Local Media Browser  "
        }
    }

    pub fn launcher_browser_path(self) -> &'static str {
        if self.is_zh() { "路径: " } else { "Path: " }
    }

    pub fn launcher_browser_files_title(self) -> &'static str {
        if self.is_zh() { "文件列表" } else { "Files" }
    }

    pub fn launcher_browser_empty(self) -> &'static str {
        if self.is_zh() {
            " (当前目录无支持的媒体文件)"
        } else {
            " (No supported media files in directory)"
        }
    }

    pub fn launcher_browser_keys(self) -> &'static str {
        if self.is_zh() {
            "[↑/↓] 移动  [Space/+] 加入队列  [-/d/Del] 移出  [a] 整目录加入  [c] 清空  [Enter/p] 播放  [Backspace/←] 上级  [Esc] 返回"
        } else {
            "[↑/↓] Move  [Space/+] Add  [-/d/Del] Remove  [a] Add Dir  [c] Clear  [Enter/p] Play  [Backspace/←] Up  [Esc] Back"
        }
    }

    pub fn launcher_queue_title(self, count: usize) -> String {
        if self.is_zh() {
            format!("待播队列 ({count})")
        } else {
            format!("Queue ({count})")
        }
    }

    pub fn launcher_queue_empty(self) -> &'static str {
        if self.is_zh() {
            " (按 Space 或 + 加入文件)"
        } else {
            " (Press Space or + to add)"
        }
    }

    pub fn launcher_queue_keys(self) -> &'static str {
        if self.is_zh() {
            " [+ 加入] [- 移出] [c 清空] [▶ Enter]"
        } else {
            " [+ Add] [- Del] [c Clear] [▶ Enter]"
        }
    }

    pub fn launcher_history_header(self) -> &'static str {
        if self.is_zh() {
            "最近播放历史记录  "
        } else {
            "Playback History  "
        }
    }

    pub fn launcher_history_hint(self) -> &'static str {
        if self.is_zh() {
            "(按 Enter 断点续播)"
        } else {
            "(Press Enter to resume)"
        }
    }

    pub fn launcher_history_title(self) -> &'static str {
        if self.is_zh() { "历史记录" } else { "History" }
    }

    pub fn launcher_history_empty(self) -> &'static str {
        if self.is_zh() {
            " (暂无播放历史记录)"
        } else {
            " (No playback history)"
        }
    }

    pub fn launcher_history_keys(self) -> &'static str {
        if self.is_zh() {
            "[Enter] 断点续播   [d] 删除此项   [c] 清空历史   [Esc] 返回主菜单"
        } else {
            "[Enter] Resume   [d] Delete   [c] Clear All   [Esc] Back"
        }
    }

    pub fn launcher_settings_header(self) -> &'static str {
        if self.is_zh() {
            "播放器设置  "
        } else {
            "Player Settings  "
        }
    }

    pub fn launcher_settings_title(self) -> &'static str {
        if self.is_zh() {
            "config.toml 设置"
        } else {
            "config.toml Settings"
        }
    }

    pub fn launcher_settings_saved(self) -> &'static str {
        if self.is_zh() {
            "已保存至 config.toml（键位自定义可直接编辑 [keys] 段）"
        } else {
            "Saved to config.toml (edit [keys] section for keybindings)"
        }
    }

    pub fn launcher_settings_keys(self) -> &'static str {
        if self.is_zh() {
            "[↑/↓] 选择   [Enter/Space/←/→] 切换与保存   [Esc] 返回主菜单"
        } else {
            "[↑/↓] Select   [Enter/Space/←/→] Toggle & Save   [Esc] Back"
        }
    }

    pub fn launcher_settings_labels(self) -> [&'static str; 14] {
        if self.is_zh() {
            [
                "列表循环模式",
                "单播自动扫同目录",
                "默认视频渲染模式",
                "硬件解码 (--hwdec)",
                "网络前向缓存 (←/→)",
                "视频回看缓存 (←/→)",
                "默认启动音量 (←/→)",
                "倍速步进 (←/→)",
                "OSD 像素字号 (←/→)",
                "OSD 气泡位置",
                "快进显示底部进度条",
                "气泡显示百分比",
                "界面语言 (←/→)",
                "保存配置到 config.toml",
            ]
        } else {
            [
                "Playlist Loop Mode",
                "Auto-scan Same Dir",
                "Default Render Mode",
                "Hardware Decode (--hwdec)",
                "Forward Cache (←/→)",
                "Back Cache (←/→)",
                "Default Volume (←/→)",
                "Speed Step (←/→)",
                "OSD Font Size (←/→)",
                "OSD Position",
                "Show Bar on Seek",
                "Show Seek Percent",
                "UI Language (←/→)",
                "Save to config.toml",
            ]
        }
    }

    pub fn launcher_save_hint(self) -> &'static str {
        if self.is_zh() {
            "按 Enter 写入"
        } else {
            "Press Enter to save"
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
