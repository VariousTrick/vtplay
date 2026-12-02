// 外挂字幕解析、自动发现、CJK 标点避头尾换行与按 PTS 同步状态管理模块
use crate::config::RenderMode;
use crate::i18n::I18n;
use crate::tui::text_width::{char_width, str_width, truncate_to_width};
use std::fs;
use std::path::{Path, PathBuf};

/// 字幕加载与校验结构化错误（与自然语言解耦，由展示层按当前语言格式化）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubError {
    NotFound(PathBuf),
    UnsupportedExtension,
    InvalidUtf8,
    ReadFailed(String),
}

impl SubError {
    pub fn format_message(&self, i18n: I18n) -> String {
        match self {
            Self::NotFound(p) => i18n.sub_err_not_found(&p.display().to_string()),
            Self::UnsupportedExtension => i18n.sub_err_unsupported_ext().to_string(),
            Self::InvalidUtf8 => i18n.sub_err_not_utf8().to_string(),
            Self::ReadFailed(detail) => i18n.sub_err_read(detail),
        }
    }
}

/// 单条字幕 Cue（时间单位：秒）
#[derive(Debug, Clone, PartialEq)]
pub struct SubtitleCue {
    pub start_secs: f64,
    pub end_secs: f64,
    pub text: String,
}

/// 字幕缓存签名：仅当显示内容、布局区域或渲染模式变化时才重绘，平时零开销
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleRenderKey {
    pub lines: Vec<String>,
    pub mode: RenderMode,
    pub avail_w: u16,
    pub term_h: u16,
    pub bottom_row: u16,
}

/// 判断路径是否为支持的外部字幕文件（当前支持 `.srt`）
pub fn is_subtitle_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("srt"))
        .unwrap_or(false)
}

/// 播放器级外挂字幕状态机（独立于 OsdState，按视频 PTS 采样）
#[derive(Debug, Clone)]
pub struct SubtitleState {
    pub tracks: Vec<PathBuf>,
    pub matched_count: usize,
    pub active_track: Option<usize>,
    pub cues: Vec<SubtitleCue>,
    pub enabled: bool,
    pub delay_secs: f64,
    pub show_menu: bool,
    pub menu_cursor: usize,
    pub last_rendered: Option<SubtitleRenderKey>,
    pub kitty_visible: bool,
    pub text_visible_rows: Option<(u16, u16)>,
}

impl Default for SubtitleState {
    fn default() -> Self {
        Self {
            tracks: Vec::new(),
            matched_count: 0,
            active_track: None,
            cues: Vec::new(),
            enabled: true,
            delay_secs: 0.0,
            show_menu: false,
            menu_cursor: 0,
            last_rendered: None,
            kitty_visible: false,
            text_visible_rows: None,
        }
    }
}

impl SubtitleState {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            ..Self::default()
        }
    }

    /// 是否有已加载并启用的字幕轨道（无字幕时用于完全跳过字幕布局与渲染开销）
    pub fn is_active(&self) -> bool {
        self.enabled && !self.cues.is_empty()
    }

    /// 重置渲染缓存（Resize、模式切换或 Kitty 清屏后调用）
    pub fn invalidate_cache(&mut self) {
        self.last_rendered = None;
        self.kitty_visible = false;
        self.text_visible_rows = None;
    }

    /// 为当前视频自动发现同目录匹配字幕，或加载 `--sub` 显式指定的字幕；失败时返回结构化错误
    pub fn load_for_video(
        &mut self,
        video_path: &Path,
        explicit_sub: Option<&Path>,
        auto_enable: bool,
    ) -> Option<SubError> {
        self.tracks.clear();
        self.matched_count = 0;
        self.active_track = None;
        self.cues.clear();
        self.delay_secs = 0.0;
        self.show_menu = false;
        self.menu_cursor = 0;
        self.enabled = auto_enable;
        self.invalidate_cache();

        if let Some(sub) = explicit_sub {
            if !sub.is_file() {
                return Some(SubError::NotFound(sub.to_path_buf()));
            }
        }

        let mut candidates = Vec::new();
        if let Some(sub) = explicit_sub {
            candidates.push(sub.to_path_buf());
        }
        for p in discover_srt_for_video(video_path) {
            if !candidates.contains(&p) {
                candidates.push(p);
            }
        }
        // 也把同目录其它 .srt 列入候选供 S 键手动切换（但不自动选中非同名文件）
        let auto_match_count = candidates.len();
        self.matched_count = auto_match_count;
        if let Some(parent) = video_path.parent() {
            for p in scan_dir_srt(parent) {
                if !candidates.contains(&p) {
                    candidates.push(p);
                }
            }
        }
        self.tracks = candidates;

        if explicit_sub.is_some() || (auto_enable && auto_match_count > 0) {
            if !self.tracks.is_empty() {
                if explicit_sub.is_some() {
                    self.enabled = true;
                }
                if let Err(err) = self.select_track(0) {
                    return Some(err);
                }
            }
        }
        None
    }

    /// 加载外部任意路径字幕（如跨目录输入或拖放加载），自动加入轨道列表并激活
    pub fn load_external_track(&mut self, path: &Path) -> std::result::Result<usize, SubError> {
        if !path.is_file() {
            return Err(SubError::NotFound(path.to_path_buf()));
        }
        if !is_subtitle_file(path) {
            return Err(SubError::UnsupportedExtension);
        }
        let idx = if let Some(pos) = self.tracks.iter().position(|p| p == path) {
            pos
        } else {
            self.tracks.push(path.to_path_buf());
            self.tracks.len() - 1
        };
        self.select_track(idx)
    }

    /// 切换到指定索引的字幕轨道并解析内容
    pub fn select_track(&mut self, idx: usize) -> std::result::Result<usize, SubError> {
        let Some(path) = self.tracks.get(idx).cloned() else {
            return Ok(0);
        };
        let raw = fs::read_to_string(&path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::InvalidData {
                SubError::InvalidUtf8
            } else {
                SubError::ReadFailed(e.to_string())
            }
        })?;
        let cues = parse_srt(&raw);
        let count = cues.len();
        self.cues = cues;
        self.active_track = Some(idx);
        self.menu_cursor = idx + 2;
        self.enabled = true;
        self.invalidate_cache();
        Ok(count)
    }

    /// 停用字幕轨道（保留候选列表以便随时重新开启）
    pub fn disable_track(&mut self) {
        self.enabled = false;
        self.invalidate_cache();
    }

    pub fn active_track_name(&self) -> Option<String> {
        self.active_track
            .and_then(|i| self.tracks.get(i))
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
    }

    /// 根据当前视频帧 PTS 查找应显示的字幕并按终端列宽换行；无字幕或当前空档返回 None
    pub fn active_lines(&self, pts_secs: f64, max_cols: usize, max_lines: usize) -> Option<Vec<String>> {
        if !self.enabled || self.cues.is_empty() {
            return None;
        }
        let target = pts_secs - self.delay_secs;
        let cue = find_cue_at(&self.cues, target)?;
        let lines = wrap_subtitle_lines(&cue.text, max_cols, max_lines);
        if lines.is_empty() {
            None
        } else {
            Some(lines)
        }
    }

    /// 构建供 `S` 键菜单展示的条目列表：(显示名称, 是否当前激活)
    /// 约定：0 = 关闭字幕，1 = 输入/拖入字幕路径，2.. = 已发现字幕轨道
    pub fn menu_items(&self, i18n: I18n) -> Vec<(String, bool)> {
        let mut items = Vec::with_capacity(self.tracks.len() + 2);
        items.push((
            i18n.sub_menu_off_item().to_string(),
            !self.enabled || self.active_track.is_none(),
        ));
        items.push((i18n.sub_menu_input_item().to_string(), false));
        for (i, path) in self.tracks.iter().enumerate() {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string());
            let active = self.enabled && self.active_track == Some(i);
            items.push((name, active));
        }
        items
    }
}

/// 二分查找当前时间命中的字幕 Cue
pub fn find_cue_at(cues: &[SubtitleCue], t: f64) -> Option<&SubtitleCue> {
    if cues.is_empty() {
        return None;
    }
    let idx = cues.partition_point(|c| c.start_secs <= t);
    // 向前检查少数几个重叠 cue，优先返回最后一个命中的
    for i in (0..idx).rev().take(4) {
        let c = &cues[i];
        if t >= c.start_secs && t <= c.end_secs {
            return Some(c);
        }
    }
    None
}

/// 解析标准 `.srt` 字幕（兼容 UTF-8 BOM、CRLF、`.` 或 `,` 毫秒分隔符，并剥离基础内联标签）
pub fn parse_srt(raw: &str) -> Vec<SubtitleCue> {
    let cleaned = raw.trim_start_matches('\u{feff}').replace("\r\n", "\n").replace('\r', "\n");
    let mut cues = Vec::new();

    for block in cleaned.split("\n\n") {
        let mut lines = block
            .lines()
            .map(str::trim_end)
            .filter(|l| !l.trim().is_empty())
            .collect::<Vec<_>>();
        if lines.is_empty() {
            continue;
        }

        // 若首行为纯数字序号则跳过
        let ts_idx = if lines[0].trim().chars().all(|c| c.is_ascii_digit()) {
            1
        } else {
            0
        };
        if ts_idx >= lines.len() {
            continue;
        }

        let Some((start_secs, end_secs)) = parse_srt_timestamp_line(lines[ts_idx]) else {
            continue;
        };
        if end_secs <= start_secs {
            continue;
        }

        let text_lines: Vec<String> = lines
            .drain((ts_idx + 1)..)
            .map(strip_inline_tags)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if text_lines.is_empty() {
            continue;
        }

        cues.push(SubtitleCue {
            start_secs,
            end_secs,
            text: text_lines.join("\n"),
        });
    }

    cues.sort_by(|a, b| a.start_secs.total_cmp(&b.start_secs));
    cues
}

fn parse_srt_timestamp_line(line: &str) -> Option<(f64, f64)> {
    let (left, right) = line.split_once("-->")?;
    let start = parse_srt_time(left.trim())?;
    let right_token = right.split_whitespace().next()?;
    let end = parse_srt_time(right_token)?;
    Some((start, end))
}

fn parse_srt_time(s: &str) -> Option<f64> {
    let norm = s.replace(',', ".");
    let (hms, ms_str) = match norm.split_once('.') {
        Some((a, b)) => (a, b),
        None => (norm.as_str(), "0"),
    };
    let mut parts = hms.split(':');
    let h: f64 = parts.next()?.trim().parse().ok()?;
    let m: f64 = parts.next()?.trim().parse().ok()?;
    let sec: f64 = parts.next()?.trim().parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    let ms_digits: String = ms_str.chars().take(3).collect();
    let ms_val: f64 = if ms_digits.is_empty() {
        0.0
    } else {
        let padded = format!("{:0<3}", ms_digits);
        padded.parse::<f64>().ok()? / 1000.0
    };
    Some(h * 3600.0 + m * 60.0 + sec + ms_val)
}

/// 剥离 SRT 中常见的 `<i>` / `<b>` / `<font ...>` 与 `{\an8}` 等基础样式标记
fn strip_inline_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '<' {
            // 仅当闭合 '>' 存在且标签不太长时才视为 HTML 样式标签
            let mut buf = String::new();
            let mut closed = false;
            for next in chars.by_ref() {
                if next == '>' {
                    closed = true;
                    break;
                }
                buf.push(next);
                if buf.len() > 64 {
                    break;
                }
            }
            if !closed {
                out.push('<');
                out.push_str(&buf);
            }
            continue;
        }
        if ch == '{' && chars.peek() == Some(&'\\') {
            for next in chars.by_ref() {
                if next == '}' {
                    break;
                }
            }
            continue;
        }
        if ch.is_control() {
            continue;
        }
        out.push(ch);
    }
    out
}

/// 在视频同目录自动发现匹配该视频文件名的 `.srt` 外挂字幕（优先精确同名，其次 `.zh` / `.chs` 等后缀）
pub fn discover_srt_for_video(video_path: &Path) -> Vec<PathBuf> {
    let Some(parent) = video_path.parent() else {
        return Vec::new();
    };
    let Some(stem) = video_path.file_stem().and_then(|s| s.to_str()) else {
        return Vec::new();
    };
    let stem_lower = stem.to_lowercase();

    let mut exact = Vec::new();
    let mut zh_tagged = Vec::new();
    let mut other_tagged = Vec::new();

    for path in scan_dir_srt(parent) {
        let Some(sub_stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let sub_lower = sub_stem.to_lowercase();
        if sub_lower == stem_lower {
            exact.push(path);
        } else if let Some(rest) = sub_lower.strip_prefix(&stem_lower) {
            if rest.starts_with('.') || rest.starts_with('_') || rest.starts_with('-') {
                let is_zh = rest.contains("zh")
                    || rest.contains("chs")
                    || rest.contains("cht")
                    || rest.contains("cn")
                    || rest.contains("tc")
                    || rest.contains("sc");
                if is_zh {
                    zh_tagged.push(path);
                } else {
                    other_tagged.push(path);
                }
            }
        }
    }

    exact.extend(zh_tagged);
    exact.extend(other_tagged);
    exact
}

/// 扫描指定目录下的所有 `.srt` 文件（按文件名升序）
pub fn scan_dir_srt(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut srts: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.eq_ignore_ascii_case("srt"))
                    .unwrap_or(false)
        })
        .collect();
    srts.sort_by(|a, b| {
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
    srts
}

fn is_no_line_start_punct(ch: char) -> bool {
    matches!(
        ch,
        '。' | '，'
            | '、'
            | '！'
            | '？'
            | '；'
            | '：'
            | '）'
            | '】'
            | '》'
            | '」'
            | '』'
            | '”'
            | '’'
            | '…'
            | '—'
            | '.'
            | ','
            | '!'
            | '?'
            | ';'
            | ':'
            | ')'
            | ']'
            | '"'
            | '\''
    )
}

/// 按终端显示列宽换行，并遵守中文标点避头尾规则（避免行首出现孤立的 `。` / `，`）
pub fn wrap_subtitle_lines(text: &str, max_cols: usize, max_lines: usize) -> Vec<String> {
    let max_cols = max_cols.max(8);
    let max_lines = max_lines.max(1);
    let mut result = Vec::new();

    for raw_line in text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if str_width(trimmed) <= max_cols {
            result.push(trimmed.to_string());
            continue;
        }

        let chars: Vec<char> = trimmed.chars().collect();
        let mut idx = 0usize;
        while idx < chars.len() {
            let mut line = String::new();
            let mut w = 0usize;
            while idx < chars.len() {
                let ch = chars[idx];
                let cw = char_width(ch);
                if w + cw > max_cols && !line.is_empty() {
                    // 标点避头尾：若下一个字符是行尾标点，且仅超出至多 2 列，直接并入本行；
                    // 若仍放不下，则把本行最后一个字带到下一行，绝不让标点孤立出现在行首。
                    if is_no_line_start_punct(ch) {
                        if w + cw <= max_cols + 2 {
                            line.push(ch);
                            idx += 1;
                            break;
                        } else if let Some(prev) = line.pop() {
                            if !line.is_empty() {
                                idx -= 1;
                                let _ = prev;
                            } else {
                                line.push(prev);
                            }
                        }
                    }
                    break;
                }
                line.push(ch);
                w += cw;
                idx += 1;
            }
            let clean = line.trim();
            if !clean.is_empty() {
                result.push(clean.to_string());
            }
        }
    }

    if result.len() > max_lines {
        result.truncate(max_lines);
        if let Some(last) = result.last_mut() {
            *last = truncate_to_width(last, max_cols);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_srt_bom_crlf_and_tags() {
        let srt = "\u{feff}1\r\n00:00:01,500 --> 00:00:04,000\r\n<i>你好，世界！</i>\r\n\r\n2\r\n00:00:05.000 --> 00:00:08.250\r\n{\\an8}第二行\r\n测试\r\n";
        let cues = parse_srt(srt);
        assert_eq!(cues.len(), 2);
        assert!((cues[0].start_secs - 1.5).abs() < 1e-6);
        assert!((cues[0].end_secs - 4.0).abs() < 1e-6);
        assert_eq!(cues[0].text, "你好，世界！");
        assert_eq!(cues[1].text, "第二行\n测试");
        assert_eq!(find_cue_at(&cues, 2.0).map(|c| c.text.as_str()), Some("你好，世界！"));
        assert!(find_cue_at(&cues, 4.5).is_none());
    }

    #[test]
    fn test_wrap_cjk_punctuation_kinsoku() {
        // 19 个全角字符 = 38 列，max_cols=38 时应保持单行；max_cols=36 时会换为 2 行且末尾句号不单独掉行
        let s = "你的腿也很细。啊，腰的位置完全不一样了。";
        assert_eq!(wrap_subtitle_lines(s, 38, 2).len(), 1);

        let wrapped = wrap_subtitle_lines(s, 36, 2);
        assert_eq!(wrapped.len(), 2);
        for l in &wrapped {
            let first = l.chars().next().unwrap();
            assert!(!is_no_line_start_punct(first), "line started with punct: {l}");
        }

        let lines2 = wrap_subtitle_lines(s, 18, 3);
        for l in &lines2 {
            let first = l.chars().next().unwrap();
            assert!(!is_no_line_start_punct(first), "line started with punct: {l}");
        }
    }

    #[test]
    fn test_strip_control_characters_in_srt() {
        let srt = "1\n00:00:01,000 --> 00:00:03,000\n\x1b[31m警告\x07内容\x1b[0m\n";
        let cues = parse_srt(srt);
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].text, "[31m警告内容[0m");
        assert!(!cues[0].text.chars().any(|c| c.is_control() && c != '\n'));
    }

    #[test]
    fn test_subtitle_state_delay_disable_and_error_reporting() {
        let mut st = SubtitleState::new(true);
        st.cues = parse_srt("1\n00:00:10,000 --> 00:00:12,000\n台词一\n");
        assert!(st.is_active());
        assert_eq!(st.active_lines(10.5, 40, 2), Some(vec!["台词一".to_string()]));
        // 延迟 +2.0s 时，原来 10s~12s 的台词应在 12s~14s 出现
        st.delay_secs = 2.0;
        assert!(st.active_lines(10.5, 40, 2).is_none());
        assert_eq!(st.active_lines(12.5, 40, 2), Some(vec!["台词一".to_string()]));

        // 停用后立即不可见
        st.disable_track();
        assert!(!st.is_active());
        assert!(st.active_lines(12.5, 40, 2).is_none());

        // 不存在的文件与非 UTF-8 编码均返回结构化错误
        let missing = Path::new("/tmp/vtplay_nonexistent_sub_12345.srt");
        assert!(matches!(st.load_external_track(missing), Err(SubError::NotFound(_))));

        let tmp = std::env::temp_dir().join("vtplay_non_utf8_test.srt");
        let _ = fs::write(&tmp, [0xffu8, 0xfe, 0x31, 0x00]);
        let err = st.load_external_track(&tmp).unwrap_err();
        let _ = fs::remove_file(&tmp);
        assert_eq!(err, SubError::InvalidUtf8);
        assert!(err.format_message(I18n(crate::i18n::Lang::ZhCn)).contains("UTF-8"));
        assert!(err.format_message(I18n(crate::i18n::Lang::EnUs)).contains("UTF-8"));
    }

    #[test]
    fn test_unrelated_srt_in_same_dir_does_not_auto_match() {
        let dir = std::env::temp_dir().join("vtplay_test_sub_unrelated");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let video = dir.join("scenic.mp4");
        let other_srt = dir.join("other_movie.srt");
        fs::write(&video, b"").unwrap();
        fs::write(&other_srt, "1\n00:00:01,000 --> 00:00:03,000\nhi\n").unwrap();

        let mut st = SubtitleState::new(true);
        assert!(st.load_for_video(&video, None, true).is_none());
        assert_eq!(st.matched_count, 0);
        assert_eq!(st.tracks.len(), 1);
        assert_eq!(st.active_track, None);
        assert!(!st.is_active());

        let _ = fs::remove_dir_all(&dir);
    }
}
