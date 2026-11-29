// 持久化用户设置（自动连播 / 自动扫描同目录）与收藏夹管理模块
use crate::error::Result;
use crate::tui::history::HistoryManager;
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

/// 获取配置根目录 (~/.config/termpv)
pub fn config_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .map(|base| base.join("termpv"))
}

/// 用户持久化偏好设置
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppSettings {
    /// 播放结束时是否自动连播列表下一集
    pub auto_next: bool,
    /// 打开单个本地视频时是否自动扫描同目录视频加入当前列表
    pub auto_scan_dir: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            auto_next: true,
            auto_scan_dir: true,
        }
    }
}

impl AppSettings {
    fn path() -> Option<PathBuf> {
        config_dir().map(|d| d.join("settings.json"))
    }

    pub fn load() -> Self {
        let Some(p) = Self::path() else {
            return Self::default();
        };
        let Ok(content) = fs::read_to_string(p) else {
            return Self::default();
        };
        Self::parse_json(&content)
    }

    pub fn save(&self) -> Result<()> {
        let Some(p) = Self::path() else {
            return Ok(());
        };
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = format!(
            "{{\n  \"auto_next\": {},\n  \"auto_scan_dir\": {}\n}}\n",
            self.auto_next, self.auto_scan_dir
        );
        fs::write(p, json)?;
        Ok(())
    }

    fn parse_json(src: &str) -> Self {
        let mut settings = Self::default();
        if let Some(v) = extract_bool_field(src, "auto_next") {
            settings.auto_next = v;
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

/// 收藏夹持久化管理器 (~/.config/termpv/favorites.json)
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
    fn test_favorites_json_roundtrip() {
        let items = vec![FavoriteItem {
            url_or_path: "/tmp/a \"b\".mp4".into(),
            title: "a \"b\".mp4".into(),
        }];
        let mut out = String::from("[\n  {\n");
        out.push_str(&format!("    \"url_or_path\": \"{}\",\n", escape_json(&items[0].url_or_path)));
        out.push_str(&format!("    \"title\": \"{}\"\n", escape_json(&items[0].title)));
        out.push_str("  }\n]\n");
        let parsed = FavoritesManager::parse_json(&out);
        assert_eq!(parsed, items);
    }
}
