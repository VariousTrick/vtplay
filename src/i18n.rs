// Factorio 风格静态条目国际化（i18n）模块：编译期 include_str! 打包 locales/*.cfg，零新依赖
use std::collections::HashMap;
use std::sync::OnceLock;

const ZH_CN_CFG: &str = include_str!("../locales/zh-CN.cfg");
const EN_US_CFG: &str = include_str!("../locales/en-US.cfg");

static ZH_CN_MAP: OnceLock<HashMap<String, String>> = OnceLock::new();
static EN_US_MAP: OnceLock<HashMap<String, String>> = OnceLock::new();

fn table_for(lang: Lang) -> &'static HashMap<String, String> {
    match lang {
        Lang::ZhCn => ZH_CN_MAP.get_or_init(|| parse_cfg(ZH_CN_CFG)),
        Lang::EnUs => EN_US_MAP.get_or_init(|| parse_cfg(EN_US_CFG)),
    }
}

/// 解析 Factorio 风格 `[section]` + `key = value` 词表（保留前导空格以兼容列表/对齐前缀）
pub fn parse_cfg(raw: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut section = String::new();

    for raw_line in raw.lines() {
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            section = trimmed[1..trimmed.len() - 1].trim().to_string();
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key_part = k.trim();
        let val_part = v.strip_prefix(' ').unwrap_or(v);
        let full_key = if section.is_empty() {
            key_part.to_string()
        } else {
            format!("{section}.{key_part}")
        };
        map.insert(full_key, val_part.to_string());
    }
    map
}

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

    pub fn display_name(self, ui_lang: Lang) -> &'static str {
        let i18n = I18n(ui_lang);
        match self {
            Self::Auto => i18n.tr("lang.auto"),
            Self::ZhCn => i18n.tr("lang.zh_cn"),
            Self::EnUs => i18n.tr("lang.en_us"),
        }
    }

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

/// 语义化双语条目访问器（文案全部来自 locales/*.cfg）
#[derive(Debug, Clone, Copy)]
pub struct I18n(pub Lang);

impl I18n {
    pub fn tr<'a>(self, key: &'a str) -> &'a str {
        if let Some(v) = table_for(self.0).get(key) {
            return v.as_str();
        }
        if let Some(v) = table_for(Lang::EnUs).get(key) {
            return v.as_str();
        }
        key
    }

    pub fn tr_fmt(self, key: &str, args: &[(&str, &str)]) -> String {
        let mut out = self.tr(key).to_string();
        for (name, val) in args {
            let pat = format!("{{{name}}}");
            out = out.replace(&pat, val);
        }
        out
    }

    // --- 字幕菜单与状态提示 ---
    pub fn sub_menu_off_item(self) -> &'static str {
        self.tr("sub.menu_off")
    }

    pub fn sub_menu_input_item(self) -> &'static str {
        self.tr("sub.menu_input")
    }

    pub fn sub_menu_title(self, count: usize) -> String {
        self.tr_fmt("sub.menu_title", &[("count", &count.to_string())])
    }

    pub fn sub_menu_hint(self) -> &'static str {
        self.tr("sub.menu_hint")
    }

    pub fn sub_loaded_notice(self, name: &str, count: usize) -> String {
        self.tr_fmt("sub.loaded_notice", &[("name", name), ("count", &count.to_string())])
    }

    pub fn sub_disabled_notice(self) -> &'static str {
        self.tr("sub.disabled_notice")
    }

    pub fn sub_none_detected(self) -> &'static str {
        self.tr("sub.none_detected")
    }

    pub fn sub_delay_notice(self, secs: f64, ms: i64) -> String {
        self.tr_fmt(
            "sub.delay_notice",
            &[("secs", &format!("{secs:+.2}")), ("ms", &format!("{ms:+}"))],
        )
    }

    pub fn sub_drop_cancelled(self) -> &'static str {
        self.tr("sub.drop_cancelled")
    }

    pub fn sub_enter_valid_path(self) -> &'static str {
        self.tr("sub.enter_valid_path")
    }

    pub fn sub_err_not_found(self, path: &str) -> String {
        self.tr_fmt("sub.err_not_found", &[("path", path)])
    }

    pub fn sub_err_unsupported_ext(self) -> &'static str {
        self.tr("sub.err_unsupported_ext")
    }

    pub fn sub_err_not_utf8(self) -> &'static str {
        self.tr("sub.err_not_utf8")
    }

    pub fn sub_err_read(self, detail: &str) -> String {
        self.tr_fmt("sub.err_read", &[("detail", detail)])
    }

    // --- 底部输入与确认条 ---
    pub fn osd_sub_path_prompt(self) -> &'static str {
        self.tr("osd.sub_path_prompt")
    }

    pub fn osd_sub_path_hint(self) -> &'static str {
        self.tr("osd.sub_path_hint")
    }

    pub fn osd_sub_confirm_prompt(self) -> &'static str {
        self.tr("osd.sub_confirm_prompt")
    }

    pub fn osd_sub_confirm_hint(self) -> &'static str {
        self.tr("osd.sub_confirm_hint")
    }

    pub fn osd_goto_prompt(self) -> &'static str {
        self.tr("osd.goto_prompt")
    }

    pub fn osd_goto_meta(self, total: &str) -> String {
        self.tr_fmt("osd.goto_meta", &[("total", total)])
    }

    pub fn osd_goto_hint(self) -> &'static str {
        self.tr("osd.goto_hint")
    }

    // --- OSD 诊断、浮层与杂项 ---
    pub fn osd_muted_tag(self) -> &'static str {
        self.tr("osd.muted_tag")
    }

    pub fn osd_orig_filter(self) -> &'static str {
        self.tr("osd.orig_filter")
    }

    pub fn osd_help_title(self) -> &'static str {
        self.tr("osd.help_title")
    }

    pub fn osd_help_hint(self) -> &'static str {
        self.tr("osd.help_hint")
    }

    pub fn lut_menu_title(self, count: usize) -> String {
        self.tr_fmt("osd.lut_menu_title", &[("count", &count.to_string())])
    }

    pub fn lut_menu_hint(self) -> &'static str {
        self.tr("osd.lut_menu_hint")
    }

    pub fn notice_lut_failed(self) -> &'static str {
        self.tr("notice.lut_failed")
    }

    pub fn notice_lut_default_failed(self) -> &'static str {
        self.tr("notice.lut_default_failed")
    }

    pub fn notice_invalid_time(self) -> &'static str {
        self.tr("notice.invalid_time")
    }

    pub fn notice_drop_one(self) -> &'static str {
        self.tr("notice.drop_one")
    }

    pub fn notice_drop_many(self) -> &'static str {
        self.tr("notice.drop_many")
    }

    pub fn notice_playlist_toggled(self, visible: bool) -> &'static str {
        if visible {
            self.tr("notice.playlist_opened")
        } else {
            self.tr("notice.playlist_closed")
        }
    }

    pub fn notice_rotation(self, label: &str) -> String {
        self.tr_fmt("notice.rotation", &[("label", label)])
    }

    pub fn notice_ab_need_b_gt_a(self) -> &'static str {
        self.tr("notice.ab_need_b_gt_a")
    }

    // --- 播放列表侧边栏 ---
    pub fn pl_tab_queue(self) -> &'static str {
        self.tr("pl.tab_queue")
    }

    pub fn pl_tab_history(self) -> &'static str {
        self.tr("pl.tab_history")
    }

    pub fn pl_tab_favorites(self) -> &'static str {
        self.tr("pl.tab_favorites")
    }

    pub fn pl_empty_queue(self) -> &'static str {
        self.tr("pl.empty_queue")
    }

    pub fn pl_empty_history(self) -> &'static str {
        self.tr("pl.empty_history")
    }

    pub fn pl_empty_favs(self) -> &'static str {
        self.tr("pl.empty_favs")
    }

    pub fn pl_help_compact(self) -> &'static str {
        self.tr("pl.help_compact")
    }

    pub fn pl_help_narrow(self) -> &'static str {
        self.tr("pl.help_narrow")
    }

    // --- 启动器界面 ---
    pub fn launcher_subtitle(self) -> &'static str {
        self.tr("launcher.subtitle")
    }

    pub fn launcher_main_menu_title(self) -> &'static str {
        self.tr("launcher.main_menu_title")
    }

    pub fn launcher_main_options(self) -> [(&'static str, &'static str); 5] {
        [
            (self.tr("launcher.opt1_title"), self.tr("launcher.opt1_desc")),
            (self.tr("launcher.opt2_title"), self.tr("launcher.opt2_desc")),
            (self.tr("launcher.opt3_title"), self.tr("launcher.opt3_desc")),
            (self.tr("launcher.opt4_title"), self.tr("launcher.opt4_desc")),
            (self.tr("launcher.opt5_title"), self.tr("launcher.opt5_desc")),
        ]
    }

    pub fn launcher_on_off(self, on: bool) -> &'static str {
        if on {
            self.tr("launcher.on")
        } else {
            self.tr("launcher.off")
        }
    }

    pub fn launcher_main_footer_loop(self) -> &'static str {
        self.tr("launcher.footer_loop")
    }

    pub fn launcher_main_footer_scan(self) -> &'static str {
        self.tr("launcher.footer_scan")
    }

    pub fn launcher_main_footer_keys(self) -> &'static str {
        self.tr("launcher.footer_keys")
    }

    pub fn launcher_net_title(self) -> &'static str {
        self.tr("launcher.net_title")
    }

    pub fn launcher_net_prompt(self) -> &'static str {
        self.tr("launcher.net_prompt")
    }

    pub fn launcher_net_err_prefix(self) -> &'static str {
        self.tr("launcher.net_err_prefix")
    }

    pub fn launcher_net_keys(self) -> &'static str {
        self.tr("launcher.net_keys")
    }

    pub fn launcher_browser_header(self) -> &'static str {
        self.tr("launcher.browser_header")
    }

    pub fn launcher_browser_path(self) -> &'static str {
        self.tr("launcher.browser_path")
    }

    pub fn launcher_browser_files_title(self) -> &'static str {
        self.tr("launcher.browser_files_title")
    }

    pub fn launcher_browser_empty(self) -> &'static str {
        self.tr("launcher.browser_empty")
    }

    pub fn launcher_browser_keys(self) -> &'static str {
        self.tr("launcher.browser_keys")
    }

    pub fn launcher_queue_title(self, count: usize) -> String {
        self.tr_fmt("launcher.queue_title", &[("count", &count.to_string())])
    }

    pub fn launcher_queue_empty(self) -> &'static str {
        self.tr("launcher.queue_empty")
    }

    pub fn launcher_queue_keys(self) -> &'static str {
        self.tr("launcher.queue_keys")
    }

    pub fn launcher_history_header(self) -> &'static str {
        self.tr("launcher.history_header")
    }

    pub fn launcher_history_hint(self) -> &'static str {
        self.tr("launcher.history_hint")
    }

    pub fn launcher_history_title(self) -> &'static str {
        self.tr("launcher.history_title")
    }

    pub fn launcher_history_empty(self) -> &'static str {
        self.tr("launcher.history_empty")
    }

    pub fn launcher_history_keys(self) -> &'static str {
        self.tr("launcher.history_keys")
    }

    pub fn launcher_settings_header(self) -> &'static str {
        self.tr("launcher.settings_header")
    }

    pub fn launcher_settings_title(self) -> &'static str {
        self.tr("launcher.settings_title")
    }

    pub fn launcher_settings_saved(self) -> &'static str {
        self.tr("launcher.settings_saved")
    }

    pub fn launcher_settings_keys(self) -> &'static str {
        self.tr("launcher.settings_keys")
    }

    pub fn launcher_settings_labels(self) -> [&'static str; 20] {
        [
            self.tr("launcher.set_loop"),
            self.tr("launcher.set_scan"),
            self.tr("launcher.set_mode"),
            self.tr("launcher.set_hwdec"),
            self.tr("launcher.set_cache"),
            self.tr("launcher.set_back_cache"),
            self.tr("launcher.set_volume"),
            self.tr("launcher.set_rotation"),
            self.tr("launcher.set_flip_h"),
            self.tr("launcher.set_flip_v"),
            self.tr("launcher.set_reset_transform"),
            self.tr("launcher.set_max_fps"),
            self.tr("launcher.set_sub_enabled"),
            self.tr("launcher.set_sub_font_size"),
            self.tr("launcher.set_osd_font_size"),
            self.tr("launcher.set_osd_pos"),
            self.tr("launcher.set_osd_bar"),
            self.tr("launcher.set_osd_pct"),
            self.tr("launcher.set_lang"),
            self.tr("launcher.set_save"),
        ]
    }

    pub fn launcher_save_hint(self) -> &'static str {
        self.tr("launcher.save_hint")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn extract_placeholders(s: &str) -> BTreeSet<String> {
        let mut set = BTreeSet::new();
        let mut rest = s;
        while let Some(start) = rest.find('{') {
            if let Some(end) = rest[start + 1..].find('}') {
                set.insert(rest[start + 1..start + 1 + end].to_string());
                rest = &rest[start + 1 + end + 1..];
            } else {
                break;
            }
        }
        set
    }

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
    fn test_cfg_keys_and_placeholders_match_100_percent() {
        let zh = parse_cfg(ZH_CN_CFG);
        let en = parse_cfg(EN_US_CFG);

        let zh_keys: BTreeSet<&String> = zh.keys().collect();
        let en_keys: BTreeSet<&String> = en.keys().collect();
        assert_eq!(zh_keys, en_keys, "zh-CN.cfg and en-US.cfg keys must match");

        for key in zh_keys {
            let zp = extract_placeholders(&zh[key]);
            let ep = extract_placeholders(&en[key]);
            assert_eq!(zp, ep, "placeholders mismatch for key `{key}`");
        }
    }

    #[test]
    fn test_all_code_keys_exist_in_cfg() {
        fn collect_rs_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    collect_rs_files(&path, out);
                } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                    out.push(path);
                }
            }
        }

        let en = parse_cfg(EN_US_CFG);
        let src_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        collect_rs_files(&src_dir, &mut files);
        assert!(!files.is_empty());

        let mut checked = 0usize;
        for file in files {
            let content = std::fs::read_to_string(&file).unwrap();
            for marker in [".tr(\"", ".tr_fmt(\""] {
                let mut rest = content.as_str();
                while let Some(pos) = rest.find(marker) {
                    let after = &rest[pos + marker.len()..];
                    if let Some(end) = after.find('"') {
                        let key = &after[..end];
                        assert!(
                            en.contains_key(key),
                            "missing i18n key `{key}` referenced in {}",
                            file.display()
                        );
                        checked += 1;
                    }
                    rest = after;
                }
            }
        }
        assert!(checked > 50);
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
