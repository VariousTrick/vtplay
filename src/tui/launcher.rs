// 交互式 TUI 启动器菜单与媒体选择器
use crate::config::RenderMode;
use crate::error::Result;
use crate::tui::guard::TerminalGuard;
use crate::tui::history::{HistoryItem, HistoryManager};
use crate::tui::playlist::PlaylistEntry;
use crate::tui::settings::{
    is_video_file, parse_dropped_media_paths, scan_dir_videos, AppSettings,
};
use crate::tui::text_width::{pad_to_width, str_width, truncate_to_width};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyModifiers};
use crossterm::terminal;
use std::fs;
use std::io::{stdout, BufWriter, Write};
use std::path::{Path, PathBuf};

/// 保证在终端 Raw Mode 下严格回车 + 换行并清除残余字符
macro_rules! wln {
    ($dst:expr) => {
        write!($dst, "\x1b[2K\r\n")
    };
    ($dst:expr, $($arg:tt)*) => {
        write!($dst, "\x1b[2K{}\r\n", format_args!($($arg)*))
    };
}

/// 支持的常见媒体扩展名
const MEDIA_EXTS: &[&str] = &[
    "mp4", "mkv", "webm", "avi", "mov", "flv", "ts", "m4v", "wmv", "mp3", "flac", "wav", "aac",
    "m4a", "ogg", "opus",
];

/// 启动目标定义（支持单文件与多选顺序队列）
#[derive(Debug, Clone)]
pub struct LaunchTarget {
    pub queue: Vec<PlaylistEntry>,
    pub start_idx: usize,
}

impl LaunchTarget {
    pub fn single(url_or_path: String, start_pts: Option<f64>) -> Self {
        Self {
            queue: vec![PlaylistEntry::from_path_or_url(url_or_path, start_pts)],
            start_idx: 0,
        }
    }
}

enum KeyOutcome {
    Continue,
    Launch(LaunchTarget),
    Quit,
}

/// 启动器子界面枚举
enum LauncherScreen {
    MainMenu {
        selected: usize,
    },
    NetworkInput {
        input: String,
        err_msg: Option<String>,
    },
    FileBrowser {
        current_dir: PathBuf,
        entries: Vec<DirEntryItem>,
        selected: usize,
        scroll: usize,
        staged_queue: Vec<PathBuf>,
    },
    History {
        items: Vec<HistoryItem>,
        selected: usize,
        scroll: usize,
    },
    Settings {
        selected: usize,
        saved_notice: bool,
    },
}

#[derive(Debug, Clone)]
struct DirEntryItem {
    is_dir: bool,
    is_parent: bool,
    name: String,
    path: PathBuf,
    size_str: String,
}

pub struct Launcher {
    screen: LauncherScreen,
    settings: AppSettings,
}

impl Default for Launcher {
    fn default() -> Self {
        Self::new()
    }
}

impl Launcher {
    pub fn new() -> Self {
        Self {
            screen: LauncherScreen::MainMenu { selected: 0 },
            settings: AppSettings::load(),
        }
    }

    /// 运行 TUI 交互式启动器主事件循环
    pub fn run(&mut self) -> Result<Option<LaunchTarget>> {
        let _guard = TerminalGuard::new()?;
        let mut out = BufWriter::with_capacity(32 * 1024, stdout());

        // 确保恢复自动换行，并定位到屏幕首行
        write!(out, "\x1b[?7h\x1b[2J\x1b[H")?;
        out.flush()?;

        loop {
            let (term_w, term_h) = terminal::size()?;
            self.render(&mut out, term_w, term_h)?;
            out.flush()?;

            match event::read()? {
                Event::Key(key) => {
                    if key.modifiers.contains(KeyModifiers::CONTROL)
                        && key.code == KeyCode::Char('c')
                    {
                        return Ok(None);
                    }

                    match self.handle_key(key)? {
                        KeyOutcome::Continue => {}
                        KeyOutcome::Launch(target) => return Ok(Some(target)),
                        KeyOutcome::Quit => return Ok(None),
                    }
                }
                Event::Paste(text) => {
                    let dropped = parse_dropped_media_paths(&text);
                    if !dropped.is_empty() {
                        let queue: Vec<PlaylistEntry> = dropped
                            .into_iter()
                            .map(|p| {
                                PlaylistEntry::from_path_or_url(
                                    p.to_string_lossy().to_string(),
                                    None,
                                )
                            })
                            .collect();
                        return Ok(Some(LaunchTarget { queue, start_idx: 0 }));
                    }
                    if let LauncherScreen::NetworkInput { input, err_msg } = &mut self.screen {
                        let clean = text.trim();
                        if !clean.is_empty() {
                            input.push_str(clean);
                            *err_msg = None;
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn handle_key(&mut self, key: KeyEvent) -> Result<KeyOutcome> {
        match &mut self.screen {
            LauncherScreen::MainMenu { selected } => {
                match key.code {
                    KeyCode::Char('q') | KeyCode::Esc => return Ok(KeyOutcome::Quit),
                    KeyCode::Up | KeyCode::Char('k') => {
                        *selected = if *selected == 0 { 4 } else { *selected - 1 };
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        *selected = (*selected + 1) % 5;
                    }
                    KeyCode::Char('a') => {
                        self.settings.loop_mode = self.settings.loop_mode.next();
                        self.settings.auto_next =
                            self.settings.loop_mode != crate::tui::settings::LoopMode::StopAtEnd;
                        let _ = self.settings.save();
                    }
                    KeyCode::Char('s') => {
                        self.settings.auto_scan_dir = !self.settings.auto_scan_dir;
                        let _ = self.settings.save();
                    }
                    KeyCode::Char('1') => return self.switch_screen(0),
                    KeyCode::Char('2') => return self.switch_screen(1),
                    KeyCode::Char('3') => return self.switch_screen(2),
                    KeyCode::Char('4') => return self.switch_screen(3),
                    KeyCode::Char('5') => return Ok(KeyOutcome::Quit),
                    KeyCode::Enter | KeyCode::Char(' ') => {
                        let cur = *selected;
                        return self.switch_screen(cur);
                    }
                    _ => {}
                }
            }
            LauncherScreen::NetworkInput { input, err_msg } => {
                match key.code {
                    KeyCode::Esc => {
                        self.screen = LauncherScreen::MainMenu { selected: 0 };
                    }
                    KeyCode::Enter => {
                        let trimmed = input.trim();
                        if trimmed.is_empty() {
                            *err_msg = Some("请输入有效的媒体流 URL 或文件路径".into());
                        } else {
                            return Ok(KeyOutcome::Launch(LaunchTarget::single(
                                trimmed.to_string(),
                                None,
                            )));
                        }
                    }
                    KeyCode::Backspace => {
                        input.pop();
                        *err_msg = None;
                    }
                    KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        input.clear();
                        *err_msg = None;
                    }
                    KeyCode::Char(c) => {
                        input.push(c);
                        *err_msg = None;
                    }
                    _ => {}
                }
            }
            LauncherScreen::FileBrowser {
                current_dir,
                entries,
                selected,
                scroll,
                staged_queue,
            } => {
                let count = entries.len();
                match key.code {
                    KeyCode::Esc => {
                        self.screen = LauncherScreen::MainMenu { selected: 1 };
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        if count > 0 {
                            *selected = if *selected == 0 { count - 1 } else { *selected - 1 };
                            if *selected < *scroll {
                                *scroll = *selected;
                            } else if *selected >= *scroll + 12 {
                                *scroll = selected.saturating_sub(11);
                            }
                        }
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if count > 0 {
                            *selected = (*selected + 1) % count;
                            if *selected >= *scroll + 12 {
                                *scroll = selected.saturating_sub(11);
                            } else if *selected < *scroll {
                                *scroll = *selected;
                            }
                        }
                    }
                    KeyCode::Char(' ') => {
                        if count > 0 && *selected < count {
                            let item = &entries[*selected];
                            if !item.is_dir {
                                if let Some(pos) = staged_queue.iter().position(|p| p == &item.path) {
                                    staged_queue.remove(pos);
                                } else {
                                    staged_queue.push(item.path.clone());
                                }
                            }
                        }
                    }
                    KeyCode::Char('+') | KeyCode::Char('=') => {
                        if count > 0 && *selected < count {
                            let item = &entries[*selected];
                            if !item.is_dir && !staged_queue.contains(&item.path) {
                                staged_queue.push(item.path.clone());
                            }
                        }
                    }
                    KeyCode::Char('-') | KeyCode::Char('d') | KeyCode::Delete => {
                        if count > 0 && *selected < count {
                            let item = &entries[*selected];
                            if let Some(pos) = staged_queue.iter().position(|p| p == &item.path) {
                                staged_queue.remove(pos);
                            } else {
                                staged_queue.pop();
                            }
                        } else {
                            staged_queue.pop();
                        }
                    }
                    KeyCode::Char('a') => {
                        let videos = scan_dir_videos(current_dir);
                        for v in videos {
                            if !staged_queue.contains(&v) {
                                staged_queue.push(v);
                            }
                        }
                    }
                    KeyCode::Char('c') => {
                        staged_queue.clear();
                    }
                    KeyCode::Char('p') if !staged_queue.is_empty() => {
                        let queue = staged_queue
                            .iter()
                            .map(|p| PlaylistEntry::from_path_or_url(p.to_string_lossy().to_string(), None))
                            .collect();
                        return Ok(KeyOutcome::Launch(LaunchTarget { queue, start_idx: 0 }));
                    }
                    KeyCode::Backspace | KeyCode::Left => {
                        if let Some(parent) = current_dir.parent() {
                            let parent_buf = parent.to_path_buf();
                            let new_entries = Self::read_directory(&parent_buf);
                            *current_dir = parent_buf;
                            *entries = new_entries;
                            *selected = 0;
                            *scroll = 0;
                        }
                    }
                    KeyCode::Enter | KeyCode::Right => {
                        if count > 0 && *selected < count {
                            let item = &entries[*selected];
                            if item.is_dir {
                                let new_dir = item.path.clone();
                                let new_entries = Self::read_directory(&new_dir);
                                *current_dir = new_dir;
                                *entries = new_entries;
                                *selected = 0;
                                *scroll = 0;
                            } else if !staged_queue.is_empty() {
                                let queue = staged_queue
                                    .iter()
                                    .map(|p| PlaylistEntry::from_path_or_url(p.to_string_lossy().to_string(), None))
                                    .collect();
                                return Ok(KeyOutcome::Launch(LaunchTarget { queue, start_idx: 0 }));
                            } else if self.settings.auto_scan_dir && is_video_file(&item.path) {
                                let siblings = scan_dir_videos(current_dir);
                                if siblings.is_empty() {
                                    return Ok(KeyOutcome::Launch(LaunchTarget::single(
                                        item.path.to_string_lossy().to_string(),
                                        None,
                                    )));
                                }
                                let start_idx = siblings
                                    .iter()
                                    .position(|p| p == &item.path)
                                    .unwrap_or(0);
                                let queue = siblings
                                    .into_iter()
                                    .map(|p| PlaylistEntry::from_path_or_url(p.to_string_lossy().to_string(), None))
                                    .collect();
                                return Ok(KeyOutcome::Launch(LaunchTarget { queue, start_idx }));
                            } else {
                                return Ok(KeyOutcome::Launch(LaunchTarget::single(
                                    item.path.to_string_lossy().to_string(),
                                    None,
                                )));
                            }
                        }
                    }
                    _ => {}
                }
            }
            LauncherScreen::History {
                items,
                selected,
                scroll,
            } => {
                let count = items.len();
                match key.code {
                    KeyCode::Esc => {
                        self.screen = LauncherScreen::MainMenu { selected: 2 };
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        if count > 0 {
                            *selected = if *selected == 0 { count - 1 } else { *selected - 1 };
                            if *selected < *scroll {
                                *scroll = *selected;
                            } else if *selected >= *scroll + 6 {
                                *scroll = selected.saturating_sub(5);
                            }
                        }
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if count > 0 {
                            *selected = (*selected + 1) % count;
                            if *selected >= *scroll + 6 {
                                *scroll = selected.saturating_sub(5);
                            } else if *selected < *scroll {
                                *scroll = *selected;
                            }
                        }
                    }
                    KeyCode::Enter => {
                        if count > 0 && *selected < count {
                            let item = &items[*selected];
                            return Ok(KeyOutcome::Launch(LaunchTarget::single(
                                item.url_or_path.clone(),
                                Some(item.last_pts),
                            )));
                        }
                    }
                    KeyCode::Char('d') | KeyCode::Delete => {
                        if count > 0 && *selected < count {
                            let _ = HistoryManager::remove(*selected);
                            *items = HistoryManager::load();
                            if *selected >= items.len() && !items.is_empty() {
                                *selected = items.len() - 1;
                            }
                        }
                    }
                    KeyCode::Char('c') => {
                        let _ = HistoryManager::clear();
                        items.clear();
                        *selected = 0;
                        *scroll = 0;
                    }
                    _ => {}
                }
            }
            LauncherScreen::Settings {
                selected,
                saved_notice,
            } => {
                *saved_notice = false;
                match key.code {
                    KeyCode::Esc | KeyCode::Char('q') => {
                        self.screen = LauncherScreen::MainMenu { selected: 3 };
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        *selected = if *selected == 0 { 9 } else { *selected - 1 };
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        *selected = (*selected + 1) % 10;
                    }
                    KeyCode::Left => {
                        if *selected == 3 {
                            self.settings.default_volume =
                                (self.settings.default_volume - 0.05).clamp(0.1, 2.0);
                            let _ = self.settings.save();
                            *saved_notice = true;
                        } else if *selected == 4 {
                            self.settings.speed_step =
                                ((self.settings.speed_step - 0.05) * 100.0).round() / 100.0;
                            self.settings.speed_step = self.settings.speed_step.clamp(0.05, 1.0);
                            let _ = self.settings.save();
                            *saved_notice = true;
                        } else if *selected == 5 {
                            self.settings.osd_font_size =
                                (self.settings.osd_font_size - 2.0).clamp(14.0, 64.0);
                            let _ = self.settings.save();
                            *saved_notice = true;
                        } else if *selected == 6 {
                            self.settings.osd_position = self.settings.osd_position.toggle();
                            let _ = self.settings.save();
                            *saved_notice = true;
                        } else if *selected == 7 {
                            self.settings.osd_bar = !self.settings.osd_bar;
                            let _ = self.settings.save();
                            *saved_notice = true;
                        } else if *selected == 8 {
                            self.settings.osd_seek_percent = !self.settings.osd_seek_percent;
                            let _ = self.settings.save();
                            *saved_notice = true;
                        } else if *selected == 2 {
                            self.settings.default_render_mode =
                                cycle_render_mode_setting(self.settings.default_render_mode, false);
                            let _ = self.settings.save();
                            *saved_notice = true;
                        }
                    }
                    KeyCode::Right | KeyCode::Enter | KeyCode::Char(' ') => {
                        match *selected {
                            0 => {
                                self.settings.loop_mode = self.settings.loop_mode.next();
                                self.settings.auto_next = self.settings.loop_mode
                                    != crate::tui::settings::LoopMode::StopAtEnd;
                            }
                            1 => {
                                self.settings.auto_scan_dir = !self.settings.auto_scan_dir;
                            }
                            2 => {
                                self.settings.default_render_mode =
                                    cycle_render_mode_setting(self.settings.default_render_mode, true);
                            }
                            3 => {
                                self.settings.default_volume =
                                    (self.settings.default_volume + 0.05).clamp(0.1, 2.0);
                            }
                            4 => {
                                self.settings.speed_step =
                                    ((self.settings.speed_step + 0.05) * 100.0).round() / 100.0;
                                self.settings.speed_step = self.settings.speed_step.clamp(0.05, 1.0);
                            }
                            5 => {
                                self.settings.osd_font_size =
                                    (self.settings.osd_font_size + 2.0).clamp(14.0, 64.0);
                            }
                            6 => {
                                self.settings.osd_position = self.settings.osd_position.toggle();
                            }
                            7 => {
                                self.settings.osd_bar = !self.settings.osd_bar;
                            }
                            8 => {
                                self.settings.osd_seek_percent = !self.settings.osd_seek_percent;
                            }
                            9 => {}
                            _ => {}
                        }
                        let _ = self.settings.save();
                        *saved_notice = true;
                    }
                    _ => {}
                }
            }
        }
        Ok(KeyOutcome::Continue)
    }

    fn switch_screen(&mut self, menu_idx: usize) -> Result<KeyOutcome> {
        match menu_idx {
            0 => {
                self.screen = LauncherScreen::NetworkInput {
                    input: String::new(),
                    err_msg: None,
                };
            }
            1 => {
                let current_dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                let entries = Self::read_directory(&current_dir);
                self.screen = LauncherScreen::FileBrowser {
                    current_dir,
                    entries,
                    selected: 0,
                    scroll: 0,
                    staged_queue: Vec::new(),
                };
            }
            2 => {
                let items = HistoryManager::load();
                self.screen = LauncherScreen::History {
                    items,
                    selected: 0,
                    scroll: 0,
                };
            }
            3 => {
                self.screen = LauncherScreen::Settings {
                    selected: 0,
                    saved_notice: false,
                };
            }
            4 => return Ok(KeyOutcome::Quit),
            _ => {}
        }
        Ok(KeyOutcome::Continue)
    }

    fn read_directory(dir: &Path) -> Vec<DirEntryItem> {
        let mut result = Vec::new();

        if let Some(parent) = dir.parent() {
            result.push(DirEntryItem {
                is_dir: true,
                is_parent: true,
                name: ".. (返回上一级目录)".into(),
                path: parent.to_path_buf(),
                size_str: "-".into(),
            });
        }

        let Ok(read_dir) = fs::read_dir(dir) else {
            return result;
        };

        let mut dirs = Vec::new();
        let mut files = Vec::new();

        for entry in read_dir.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();

            // 忽略隐藏文件
            if name.starts_with('.') {
                continue;
            }

            if let Ok(ft) = entry.file_type() {
                if ft.is_dir() {
                    dirs.push(DirEntryItem {
                        is_dir: true,
                        is_parent: false,
                        name: format!("{name}/"),
                        path,
                        size_str: "<目录>".into(),
                    });
                } else if ft.is_file() {
                    if let Some(ext) = path.extension().and_then(|s| s.to_str()) {
                        if MEDIA_EXTS.contains(&ext.to_lowercase().as_str()) {
                            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                            let size_str = format_bytes(size);
                            files.push(DirEntryItem {
                                is_dir: false,
                                is_parent: false,
                                name,
                                path,
                                size_str,
                            });
                        }
                    }
                }
            }
        }

        dirs.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        files.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));

        result.extend(dirs);
        result.extend(files);
        result
    }

    fn render<W: Write>(&self, out: &mut W, term_w: u16, term_h: u16) -> Result<()> {
        // 全屏清除并定位到屏幕左上角
        write!(out, "\x1b[2J\x1b[H")?;

        match &self.screen {
            LauncherScreen::MainMenu { selected } => {
                self.render_main_menu(out, *selected, term_w, term_h)?;
            }
            LauncherScreen::NetworkInput { input, err_msg } => {
                self.render_network_input(out, input, err_msg.as_deref(), term_w)?;
            }
            LauncherScreen::FileBrowser {
                current_dir,
                entries,
                selected,
                scroll,
                staged_queue,
            } => {
                self.render_file_browser(
                    out,
                    current_dir,
                    entries,
                    *selected,
                    *scroll,
                    staged_queue,
                    term_w,
                    term_h,
                )?;
            }
            LauncherScreen::History {
                items,
                selected,
                scroll,
            } => {
                self.render_history(out, items, *selected, *scroll, term_w, term_h)?;
            }
            LauncherScreen::Settings {
                selected,
                saved_notice,
            } => {
                self.render_settings(out, *selected, *saved_notice, term_w)?;
            }
        }

        // 清除下方剩余未被覆盖的旧屏幕内容
        write!(out, "\x1b[J")?;

        Ok(())
    }

    fn render_main_menu<W: Write>(
        &self,
        out: &mut W,
        selected: usize,
        term_w: u16,
        _term_h: u16,
    ) -> Result<()> {
        let logo = [
            "██╗   ██╗████████╗██████╗ ██╗      █████╗ ██╗   ██╗",
            "██║   ██║╚══██╔══╝██╔══██╗██║     ██╔══██╗╚██╗ ██╔╝",
            "██║   ██║   ██║   ██████╔╝██║     ███████║ ╚████╔╝ ",
            "╚██╗ ██╔╝   ██║   ██╔═══╝ ██║     ██╔══██║  ╚██╔╝  ",
            " ╚████╔╝    ██║   ██║     ███████╗██║  ██║   ██║   ",
            "  ╚═══╝     ╚═╝   ╚═╝     ╚══════╝╚═╝  ╚═╝   ╚═╝   ",
        ];

        let tw = term_w as usize;
        let box_w = tw.saturating_sub(4).clamp(44, 72);
        let inner_w = box_w - 2;
        let left_margin = tw.saturating_sub(box_w) / 2;
        let pad_l = " ".repeat(left_margin);

        wln!(out)?;
        if tw >= 56 {
            for line in &logo {
                let lw = str_width(line);
                let logo_pad = " ".repeat(tw.saturating_sub(lw) / 2);
                wln!(out, "{logo_pad}\x1b[38;2;137;220;235;1m{line}\x1b[0m")?;
            }
            let sub = "vtplay v0.3.7  •  终端媒体播放器";
            let sub_pad = " ".repeat(tw.saturating_sub(str_width(sub)) / 2);
            wln!(out, "{sub_pad}\x1b[38;2;249;226;175m{sub}\x1b[0m")?;
        } else {
            wln!(
                out,
                "{pad_l}\x1b[38;2;137;220;235;1m▶ vtplay\x1b[0m \x1b[38;2;249;226;175m(v0.3.7)\x1b[0m"
            )?;
        }
        wln!(out)?;

        let options = [
            ("播放网络流媒体", "HTTP / HTTPS / RTSP / RTMP 直链"),
            ("浏览本地媒体文件", "目录选片与待播队列管理"),
            ("最近播放历史记录", "断点续播与历史管理"),
            ("播放器设置与配置", "连播 / 渲染模式 / 音量 / config.toml"),
            ("退出播放器", "退出 vtplay"),
        ];

        let top_border = format!("╭{}╮", "─".repeat(inner_w));
        let bot_border = format!("╰{}╯", "─".repeat(inner_w));
        wln!(out, "{pad_l}\x1b[38;2;69;71;90m{top_border}\x1b[0m")?;

        let title_col_w = 22usize.min(inner_w.saturating_sub(10));
        let desc_col_w = inner_w.saturating_sub(title_col_w + 8);

        for (i, (title, desc)) in options.iter().enumerate() {
            let t_col = pad_to_width(title, title_col_w);
            let d_col = pad_to_width(desc, desc_col_w);
            if i == selected {
                wln!(
                    out,
                    "{pad_l}\x1b[38;2;69;71;90m│\x1b[48;2;28;76;112;38;2;255;255;255;1m ▸ [{}] {}  {} \x1b[0m\x1b[38;2;69;71;90m│\x1b[0m",
                    i + 1,
                    t_col,
                    d_col
                )?;
            } else {
                wln!(
                    out,
                    "{pad_l}\x1b[38;2;69;71;90m│\x1b[0m   \x1b[38;2;205;214;244m[{}] {}\x1b[0m  \x1b[38;2;127;132;156m{}\x1b[0m \x1b[38;2;69;71;90m│\x1b[0m",
                    i + 1,
                    t_col,
                    d_col
                )?;
            }
        }

        wln!(out, "{pad_l}\x1b[38;2;69;71;90m{bot_border}\x1b[0m")?;
        wln!(out)?;

        let loop_lbl = self.settings.loop_mode.display_name();
        let auto_scan_lbl = if self.settings.auto_scan_dir { "开" } else { "关" };
        wln!(
            out,
            "{pad_l}\x1b[38;2;147;153;178m[a] 连播: \x1b[38;2;166;227;161;1m{loop_lbl}\x1b[0m   \x1b[38;2;147;153;178m[s] 自动扫同目录: \x1b[38;2;166;227;161;1m{auto_scan_lbl}\x1b[0m"
        )?;
        wln!(
            out,
            "{pad_l}\x1b[38;2;108;112;134m[↑/↓ j/k] 选择   [Enter] 确认   [1-5] 直达   [q/Esc] 退出\x1b[0m"
        )?;

        Ok(())
    }

    fn render_network_input<W: Write>(
        &self,
        out: &mut W,
        input: &str,
        err_msg: Option<&str>,
        term_w: u16,
    ) -> Result<()> {
        wln!(out)?;
        wln!(
            out,
            "  \x1b[38;2;0;215;215;1m🌐 播放网络流媒体\x1b[0m"
        )?;
        wln!(
            out,
            "  \x1b[38;2;140;150;170m请输入或直接粘贴媒体流链接（支持 PikPak、HTTP(S)、RTSP 等）：\x1b[0m"
        )?;
        wln!(out)?;

        let box_w = (term_w as usize).saturating_sub(6).clamp(30, 85);
        let h_line: String = "─".repeat(box_w);

        wln!(out, "  \x1b[38;2;90;140;175m┌{}┐\x1b[0m", h_line)?;

        let inner_w = box_w.saturating_sub(4);
        let display_input = if input.chars().count() > inner_w {
            let skip_chars = input.chars().count().saturating_sub(inner_w);
            format!("...{}", input.chars().skip(skip_chars + 3).collect::<String>())
        } else {
            input.to_string()
        };

        wln!(
            out,
            "  \x1b[38;2;90;140;175m│\x1b[0m  \x1b[38;2;255;255;255;1m{:<inner_w$}\x1b[38;2;0;215;215;5m█\x1b[0m \x1b[38;2;90;140;175m│\x1b[0m",
            display_input,
            inner_w = inner_w
        )?;

        wln!(out, "  \x1b[38;2;90;140;175m└{}┘\x1b[0m", h_line)?;
        wln!(out)?;

        if let Some(err) = err_msg {
            wln!(out, "  \x1b[38;2;255;85;85;1m⚠ {err}\x1b[0m")?;
            wln!(out)?;
        }

        wln!(
            out,
            "  \x1b[38;2;130;140;160m[Enter] 开始解析播放   [Ctrl+U] 清空输入   [Esc] 返回主菜单\x1b[0m"
        )?;

        Ok(())
    }

    fn render_file_browser<W: Write>(
        &self,
        out: &mut W,
        current_dir: &Path,
        entries: &[DirEntryItem],
        selected: usize,
        scroll: usize,
        staged_queue: &[PathBuf],
        term_w: u16,
        term_h: u16,
    ) -> Result<()> {
        let tw = (term_w as usize).saturating_sub(4).max(40);
        let dual_pane = tw >= 74;
        let left_w = if dual_pane { (tw * 58) / 100 } else { tw };
        let right_w = if dual_pane { tw - left_w - 2 } else { 0 };
        let left_inner = left_w.saturating_sub(2);
        let right_inner = right_w.saturating_sub(2);

        wln!(out)?;
        let path_max = tw.saturating_sub(14).max(16);
        let path_str = truncate_to_width(&current_dir.to_string_lossy(), path_max);
        wln!(
            out,
            "  \x1b[38;2;137;220;235;1m本地媒体浏览器\x1b[0m  \x1b[38;2;147;153;178m路径:\x1b[0m \x1b[38;2;249;226;175m{path_str}\x1b[0m"
        )?;

        let visible_lines = (term_h as usize).saturating_sub(9).clamp(6, 16);
        let end = (scroll + visible_lines).min(entries.len());

        // 顶部边框（左栏：目录文件；右栏：待播队列）
        let left_title = " 文件列表 ";
        let left_dashes = left_inner.saturating_sub(str_width(left_title) + 1);
        let left_top = format!("╭─{left_title}{}╮", "─".repeat(left_dashes));

        if dual_pane {
            let right_title = format!(" 待播队列 ({}) ", staged_queue.len());
            let right_dashes = right_inner.saturating_sub(str_width(&right_title) + 1);
            let right_top = format!("╭─{right_title}{}╮", "─".repeat(right_dashes));
            wln!(
                out,
                "  \x1b[38;2;69;71;90m{left_top}  {right_top}\x1b[0m"
            )?;
        } else {
            wln!(out, "  \x1b[38;2;69;71;90m{left_top}\x1b[0m")?;
        }

        let total_rows = visible_lines;
        for row_idx in 0..total_rows {
            // 渲染左栏行
            let entry_idx = scroll + row_idx;
            let left_cell = if entries.is_empty() && row_idx == 0 {
                let msg = pad_to_width(" (当前目录无支持的媒体文件)", left_inner);
                format!("\x1b[38;2;127;132;156m{msg}\x1b[0m")
            } else if entry_idx < end {
                let item = &entries[entry_idx];
                let is_sel = entry_idx == selected;
                let queue_pos = if !item.is_dir {
                    staged_queue.iter().position(|p| p == &item.path)
                } else {
                    None
                };

                let marker = if let Some(pos) = queue_pos {
                    format!("[{:>2}]", pos + 1)
                } else if item.is_parent {
                    "[..]".to_string()
                } else if item.is_dir {
                    "[D] ".to_string()
                } else {
                    "    ".to_string()
                };

                let size_w = 9usize;
                let prefix_w = 3 + str_width(&marker) + 1;
                let name_w = left_inner.saturating_sub(prefix_w + size_w + 1).max(8);
                let name_col = pad_to_width(&item.name, name_w);
                let size_col = format!("{:>size_w$}", item.size_str);

                if is_sel {
                    format!(
                        "\x1b[48;2;28;76;112;38;2;255;255;255;1m ▸ {marker} {name_col} {size_col}\x1b[0m"
                    )
                } else {
                    let (m_col, n_col) = if queue_pos.is_some() {
                        ("\x1b[38;2;166;227;161;1m", "\x1b[38;2;166;227;161m")
                    } else if item.is_dir {
                        ("\x1b[38;2;137;180;250m", "\x1b[38;2;137;180;250m")
                    } else {
                        ("\x1b[38;2;108;112;134m", "\x1b[38;2;205;214;244m")
                    };
                    format!(
                        "   {m_col}{marker}\x1b[0m {n_col}{name_col}\x1b[0m \x1b[38;2;127;132;156m{size_col}\x1b[0m"
                    )
                }
            } else {
                " ".repeat(left_inner)
            };

            if dual_pane {
                // 渲染右栏待播队列行
                let right_cell = if staged_queue.is_empty() && row_idx == 0 {
                    let msg = pad_to_width(" (按 Space/+ 加入文件到队列)", right_inner);
                    format!("\x1b[38;2;127;132;156m{msg}\x1b[0m")
                } else if row_idx + 1 == total_rows {
                    let bar = pad_to_width(" [+ 加入] [- 移出] [c 清空] [▶ Enter]", right_inner);
                    format!("\x1b[38;2;137;220;235m{bar}\x1b[0m")
                } else if row_idx < staged_queue.len() && row_idx + 1 < total_rows {
                    let p = &staged_queue[row_idx];
                    let fname = p
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("unknown");
                    let line = format!(" {:>2}. {}", row_idx + 1, fname);
                    let padded = pad_to_width(&line, right_inner);
                    format!("\x1b[38;2;166;227;161m{padded}\x1b[0m")
                } else {
                    " ".repeat(right_inner)
                };

                wln!(
                    out,
                    "  \x1b[38;2;69;71;90m│\x1b[0m{left_cell}\x1b[38;2;69;71;90m│\x1b[0m  \x1b[38;2;69;71;90m│\x1b[0m{right_cell}\x1b[38;2;69;71;90m│\x1b[0m"
                )?;
            } else {
                wln!(
                    out,
                    "  \x1b[38;2;69;71;90m│\x1b[0m{left_cell}\x1b[38;2;69;71;90m│\x1b[0m"
                )?;
            }
        }

        let left_bot = format!("╰{}╯", "─".repeat(left_inner));
        if dual_pane {
            let right_bot = format!("╰{}╯", "─".repeat(right_inner));
            wln!(
                out,
                "  \x1b[38;2;69;71;90m{left_bot}  {right_bot}\x1b[0m"
            )?;
        } else {
            wln!(out, "  \x1b[38;2;69;71;90m{left_bot}\x1b[0m")?;
        }

        wln!(
            out,
            "  \x1b[38;2;127;132;156m[↑/↓] 移动  [Space/+] 加入队列  [-/d/Del] 移出  [a] 整目录加入  [c] 清空  [Enter/p] 播放  [Backspace/←] 上级  [Esc] 返回\x1b[0m"
        )?;

        Ok(())
    }

    fn render_history<W: Write>(
        &self,
        out: &mut W,
        items: &[HistoryItem],
        selected: usize,
        scroll: usize,
        term_w: u16,
        term_h: u16,
    ) -> Result<()> {
        let box_w = (term_w as usize).saturating_sub(4).clamp(46, 86);
        let inner_w = box_w - 2;

        wln!(out)?;
        wln!(
            out,
            "  \x1b[38;2;137;220;235;1m最近播放历史记录\x1b[0m  \x1b[38;2;127;132;156m(按 Enter 断点续播)\x1b[0m"
        )?;
        wln!(
            out,
            "  \x1b[38;2;69;71;90m╭{}╮\x1b[0m",
            "─".repeat(inner_w)
        )?;

        if items.is_empty() {
            let empty = pad_to_width(" (暂无播放历史记录)", inner_w);
            wln!(
                out,
                "  \x1b[38;2;69;71;90m│\x1b[38;2;127;132;156m{empty}\x1b[38;2;69;71;90m│\x1b[0m"
            )?;
        } else {
            let visible_items = (term_h as usize).saturating_sub(10).clamp(2, 6);
            let end = (scroll + visible_items).min(items.len());

            for i in scroll..end {
                let item = &items[i];
                let is_sel = i == selected;
                let tag = if item.url_or_path.starts_with("http") { "[NET] " } else { "[FILE]" };
                let title_w = inner_w.saturating_sub(16).max(16);
                let title_col = pad_to_width(&item.title, title_w);
                let row1 = pad_to_width(&format!(" {} [{}] {} {}", if is_sel { "▸" } else { " " }, i + 1, tag, title_col), inner_w);

                let pts_str = HistoryItem::format_duration(item.last_pts);
                let dur_str = HistoryItem::format_duration(item.total_secs);
                let pct = item.progress_pct();
                let rel_time = item.format_relative_time();
                let meta = pad_to_width(&format!("     进度 [{} / {}] ({:.0}%)  •  {}", pts_str, dur_str, pct, rel_time), inner_w);

                if is_sel {
                    wln!(out, "  \x1b[38;2;69;71;90m│\x1b[48;2;28;76;112;38;2;255;255;255;1m{row1}\x1b[0m\x1b[38;2;69;71;90m│\x1b[0m")?;
                    wln!(out, "  \x1b[38;2;69;71;90m│\x1b[38;2;249;226;175m{meta}\x1b[0m\x1b[38;2;69;71;90m│\x1b[0m")?;
                } else {
                    wln!(out, "  \x1b[38;2;69;71;90m│\x1b[38;2;205;214;244m{row1}\x1b[0m\x1b[38;2;69;71;90m│\x1b[0m")?;
                    wln!(out, "  \x1b[38;2;69;71;90m│\x1b[38;2;108;112;134m{meta}\x1b[0m\x1b[38;2;69;71;90m│\x1b[0m")?;
                }
            }
        }

        wln!(
            out,
            "  \x1b[38;2;69;71;90m╰{}╯\x1b[0m",
            "─".repeat(inner_w)
        )?;
        wln!(
            out,
            "  \x1b[38;2;127;132;156m[Enter] 断点续播   [d] 删除此项   [c] 清空历史   [Esc] 返回主菜单\x1b[0m"
        )?;

        Ok(())
    }

    fn render_settings<W: Write>(
        &self,
        out: &mut W,
        selected: usize,
        saved_notice: bool,
        term_w: u16,
    ) -> Result<()> {
        let box_w = (term_w as usize).saturating_sub(4).clamp(50, 82);
        let inner_w = box_w - 2;

        wln!(out)?;
        let cfg_path = AppSettings::config_path()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| "~/.config/vtplay/config.toml".to_string());
        wln!(
            out,
            "  \x1b[38;2;137;220;235;1m播放器设置\x1b[0m  \x1b[38;2;127;132;156m({})\x1b[0m",
            truncate_to_width(&cfg_path, box_w.saturating_sub(14))
        )?;
        wln!(out, "  \x1b[38;2;69;71;90m╭{}╮\x1b[0m", "─".repeat(inner_w))?;

        let mode_lbl = match self.settings.default_render_mode {
            RenderMode::Auto => "Auto (自动侦测)",
            RenderMode::Kitty => "Kitty (图形协议)",
            RenderMode::Sixel => "Sixel (回退半块)",
            RenderMode::HalfBlock => "HalfBlock (真彩半块)",
            RenderMode::Braille => "Braille (2×4 盲文)",
            RenderMode::Ascii => "ASCII",
        };
        let vol_pct = (self.settings.default_volume * 100.0).round() as u32;

        let rows = [
            ("列表循环模式", self.settings.loop_mode.display_name().to_string()),
            ("单播自动扫同目录", if self.settings.auto_scan_dir { "开启" } else { "关闭" }.to_string()),
            ("默认视频渲染模式", mode_lbl.to_string()),
            ("默认启动音量 (←/→)", format!("{vol_pct}%")),
            ("倍速步进 (←/→)", format!("{:.2}x", self.settings.speed_step)),
            ("OSD 像素字号 (←/→)", format!("{:.0} px", self.settings.osd_font_size)),
            ("OSD 气泡位置", self.settings.osd_position.display_name().to_string()),
            ("快进显示底部进度条", if self.settings.osd_bar { "开启" } else { "关闭" }.to_string()),
            ("气泡显示百分比", if self.settings.osd_seek_percent { "开启" } else { "关闭" }.to_string()),
            ("保存配置到 config.toml", "按 Enter 写入".to_string()),
        ];

        let label_w = 24usize.min(inner_w / 2);
        let val_w = inner_w.saturating_sub(label_w + 6);

        for (i, (label, val)) in rows.iter().enumerate() {
            let l_col = pad_to_width(label, label_w);
            let v_col = pad_to_width(val, val_w);
            if i == selected {
                wln!(
                    out,
                    "  \x1b[38;2;69;71;90m│\x1b[48;2;28;76;112;38;2;255;255;255;1m ▸ {l_col} : {v_col}\x1b[0m\x1b[38;2;69;71;90m│\x1b[0m"
                )?;
            } else {
                wln!(
                    out,
                    "  \x1b[38;2;69;71;90m│\x1b[0m   \x1b[38;2;205;214;244m{l_col}\x1b[0m : \x1b[38;2;166;227;161m{v_col}\x1b[0m\x1b[38;2;69;71;90m│\x1b[0m"
                )?;
            }
        }

        wln!(out, "  \x1b[38;2;69;71;90m╰{}╯\x1b[0m", "─".repeat(inner_w))?;

        if !self.settings.config_warnings.is_empty() {
            for warn in self.settings.config_warnings.iter().take(2) {
                wln!(out, "  \x1b[38;2;249;226;175;1m! {warn}\x1b[0m")?;
            }
        } else if saved_notice {
            wln!(
                out,
                "  \x1b[38;2;166;227;161;1m已保存至 config.toml（键位自定义可直接编辑 [keys] 段）\x1b[0m"
            )?;
        }

        wln!(
            out,
            "  \x1b[38;2;127;132;156m[↑/↓] 选择   [Enter/Space/←/→] 切换与保存   [Esc] 返回主菜单\x1b[0m"
        )?;

        Ok(())
    }
}

fn cycle_render_mode_setting(mode: RenderMode, forward: bool) -> RenderMode {
    let order = [
        RenderMode::Auto,
        RenderMode::Kitty,
        RenderMode::HalfBlock,
        RenderMode::Braille,
        RenderMode::Ascii,
    ];
    let pos = order.iter().position(|&m| m == mode).unwrap_or(0);
    let next = if forward {
        (pos + 1) % order.len()
    } else if pos == 0 {
        order.len() - 1
    } else {
        pos - 1
    };
    order[next]
}

fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 * 1024 {
        format!("{:.1} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    } else if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}
