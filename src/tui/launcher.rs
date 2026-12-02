// 交互式 TUI 启动器状态与交互逻辑（纯 UI 渲染已抽离至 launcher_ui.rs）
use crate::config::RenderMode;
use crate::error::Result;
use crate::tui::guard::TerminalGuard;
use crate::tui::history::{HistoryItem, HistoryManager};
use crate::tui::launcher_ui::draw_launcher_ui;
use crate::tui::playlist::PlaylistEntry;
use crate::tui::settings::{
    AppSettings, is_video_file, parse_dropped_media_paths, scan_dir_videos,
};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use std::fs;
use std::io::stdout;
use std::path::{Path, PathBuf};

/// 支持的常见视频扩展名（仅视频，不收录纯音频）
const MEDIA_EXTS: &[&str] = &[
    "mp4", "mkv", "webm", "avi", "mov", "flv", "ts", "m4v", "wmv",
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

/// 启动器子界面枚举（由 launcher_ui.rs 负责渲染）
pub(crate) enum LauncherScreen {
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
pub(crate) struct DirEntryItem {
    pub is_dir: bool,
    pub is_parent: bool,
    pub name: String,
    pub path: PathBuf,
    pub size_str: String,
}

pub struct Launcher {
    screen: LauncherScreen,
    settings: AppSettings,
    status_msg: Option<String>,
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
            status_msg: None,
        }
    }

    pub fn set_status_message(&mut self, msg: String) {
        self.status_msg = Some(msg);
    }

    /// 运行 TUI 交互式启动器主事件循环
    pub fn run(&mut self) -> Result<Option<LaunchTarget>> {
        self.settings = AppSettings::load();
        let _guard = TerminalGuard::new()?;
        let backend = CrosstermBackend::new(stdout());
        let mut terminal = Terminal::new(backend)?;
        terminal.clear()?;

        loop {
            terminal.draw(|f| {
                draw_launcher_ui(f, &self.screen, &self.settings, self.status_msg.as_deref())
            })?;

            match event::read()? {
                Event::Key(key) => {
                    self.status_msg = None;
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
                        return Ok(Some(LaunchTarget {
                            queue,
                            start_idx: 0,
                        }));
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
            LauncherScreen::MainMenu { selected } => match key.code {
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
            },
            LauncherScreen::NetworkInput { input, err_msg } => match key.code {
                KeyCode::Esc => {
                    self.screen = LauncherScreen::MainMenu { selected: 0 };
                }
                KeyCode::Enter => {
                    let trimmed = input.trim();
                    if trimmed.is_empty() {
                        let msg = crate::i18n::I18n(self.settings.language.resolve())
                            .tr("launcher.net_invalid_input");
                        *err_msg = Some(msg.into());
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
            },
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
                            *selected = if *selected == 0 {
                                count - 1
                            } else {
                                *selected - 1
                            };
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
                                if let Some(pos) = staged_queue.iter().position(|p| p == &item.path)
                                {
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
                            .map(|p| {
                                PlaylistEntry::from_path_or_url(
                                    p.to_string_lossy().to_string(),
                                    None,
                                )
                            })
                            .collect();
                        return Ok(KeyOutcome::Launch(LaunchTarget {
                            queue,
                            start_idx: 0,
                        }));
                    }
                    KeyCode::Backspace | KeyCode::Left => {
                        if let Some(parent) = current_dir.parent() {
                            let parent_buf = parent.to_path_buf();
                            let new_entries = Self::read_directory(&parent_buf, self.settings.language.resolve());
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
                                let new_entries = Self::read_directory(&new_dir, self.settings.language.resolve());
                                *current_dir = new_dir;
                                *entries = new_entries;
                                *selected = 0;
                                *scroll = 0;
                            } else if !staged_queue.is_empty() {
                                let queue = staged_queue
                                    .iter()
                                    .map(|p| {
                                        PlaylistEntry::from_path_or_url(
                                            p.to_string_lossy().to_string(),
                                            None,
                                        )
                                    })
                                    .collect();
                                return Ok(KeyOutcome::Launch(LaunchTarget {
                                    queue,
                                    start_idx: 0,
                                }));
                            } else if self.settings.auto_scan_dir && is_video_file(&item.path) {
                                let siblings = scan_dir_videos(current_dir);
                                if siblings.is_empty() {
                                    return Ok(KeyOutcome::Launch(LaunchTarget::single(
                                        item.path.to_string_lossy().to_string(),
                                        None,
                                    )));
                                }
                                let start_idx =
                                    siblings.iter().position(|p| p == &item.path).unwrap_or(0);
                                let queue = siblings
                                    .into_iter()
                                    .map(|p| {
                                        PlaylistEntry::from_path_or_url(
                                            p.to_string_lossy().to_string(),
                                            None,
                                        )
                                    })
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
                            *selected = if *selected == 0 {
                                count - 1
                            } else {
                                *selected - 1
                            };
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
                        *selected = if *selected == 0 { 13 } else { *selected - 1 };
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        *selected = (*selected + 1) % 14;
                    }
                    KeyCode::Left => {
                        if *selected == 3 {
                            self.settings.hwdec = self.settings.hwdec.cycle(false);
                            let _ = self.settings.save();
                            *saved_notice = true;
                        } else if *selected == 4 {
                            self.settings.cache_mb =
                                self.settings.cache_mb.saturating_sub(16).clamp(16, 2048);
                            let _ = self.settings.save();
                            *saved_notice = true;
                        } else if *selected == 5 {
                            self.settings.back_cache_mb =
                                self.settings.back_cache_mb.saturating_sub(8).clamp(8, 512);
                            let _ = self.settings.save();
                            *saved_notice = true;
                        } else if *selected == 6 {
                            self.settings.default_volume =
                                (self.settings.default_volume - 0.05).clamp(0.1, 2.0);
                            let _ = self.settings.save();
                            *saved_notice = true;
                        } else if *selected == 7 {
                            self.settings.speed_step =
                                ((self.settings.speed_step - 0.05) * 100.0).round() / 100.0;
                            self.settings.speed_step = self.settings.speed_step.clamp(0.05, 1.0);
                            let _ = self.settings.save();
                            *saved_notice = true;
                        } else if *selected == 8 {
                            self.settings.osd_font_size =
                                (self.settings.osd_font_size - 2.0).clamp(14.0, 64.0);
                            let _ = self.settings.save();
                            *saved_notice = true;
                        } else if *selected == 9 {
                            self.settings.osd_position = self.settings.osd_position.toggle();
                            let _ = self.settings.save();
                            *saved_notice = true;
                        } else if *selected == 10 {
                            self.settings.osd_bar = !self.settings.osd_bar;
                            let _ = self.settings.save();
                            *saved_notice = true;
                        } else if *selected == 11 {
                            self.settings.osd_seek_percent = !self.settings.osd_seek_percent;
                            let _ = self.settings.save();
                            *saved_notice = true;
                        } else if *selected == 12 {
                            self.settings.language = self.settings.language.cycle(false);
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
                                self.settings.default_render_mode = cycle_render_mode_setting(
                                    self.settings.default_render_mode,
                                    true,
                                );
                            }
                            3 => {
                                self.settings.hwdec = self.settings.hwdec.cycle(true);
                            }
                            4 => {
                                self.settings.cache_mb =
                                    (self.settings.cache_mb + 16).clamp(16, 2048);
                            }
                            5 => {
                                self.settings.back_cache_mb =
                                    (self.settings.back_cache_mb + 8).clamp(8, 512);
                            }
                            6 => {
                                self.settings.default_volume =
                                    (self.settings.default_volume + 0.05).clamp(0.1, 2.0);
                            }
                            7 => {
                                self.settings.speed_step =
                                    ((self.settings.speed_step + 0.05) * 100.0).round() / 100.0;
                                self.settings.speed_step =
                                    self.settings.speed_step.clamp(0.05, 1.0);
                            }
                            8 => {
                                self.settings.osd_font_size =
                                    (self.settings.osd_font_size + 2.0).clamp(14.0, 64.0);
                            }
                            9 => {
                                self.settings.osd_position = self.settings.osd_position.toggle();
                            }
                            10 => {
                                self.settings.osd_bar = !self.settings.osd_bar;
                            }
                            11 => {
                                self.settings.osd_seek_percent = !self.settings.osd_seek_percent;
                            }
                            12 => {
                                self.settings.language = self.settings.language.cycle(true);
                            }
                            13 => {}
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
                let entries = Self::read_directory(&current_dir, self.settings.language.resolve());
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

    fn read_directory(dir: &Path, lang: crate::i18n::Lang) -> Vec<DirEntryItem> {
        let i18n = crate::i18n::I18n(lang);
        let mut result = Vec::new();

        if let Some(parent) = dir.parent() {
            result.push(DirEntryItem {
                is_dir: true,
                is_parent: true,
                name: i18n.tr("launcher.browser_parent_dir").into(),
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
                        size_str: i18n.tr("launcher.browser_dir_tag").into(),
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
}

fn cycle_render_mode_setting(mode: RenderMode, forward: bool) -> RenderMode {
    let order = [
        RenderMode::Auto,
        RenderMode::Kitty,
        RenderMode::Sixel,
        RenderMode::Sextant,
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
