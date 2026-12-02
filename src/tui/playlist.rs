// 右侧分屏三分区播放列表（当前列表 / 历史记录 / 收藏夹）状态管理与渲染组件
use crate::i18n::I18n;
use crate::tui::history::{HistoryItem, HistoryManager};
use crate::tui::osd::{
    C_BADGE_BG, C_CYAN, C_GREEN, C_PEACH, C_PURPLE, C_RESET, C_TEXT_DIM, C_TEXT_MAIN, C_TEXT_MUTED,
    C_YELLOW,
};
use crate::tui::settings::{AppSettings, FavoriteItem, FavoritesManager, LoopMode};
use crate::tui::text_width::{str_width, truncate_to_width};
use std::fmt::Write as FmtWrite;

/// 播放列表顶部三个 Tab 分区
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaylistTab {
    Queue,
    History,
    Favorites,
}

impl PlaylistTab {
    pub fn next(self) -> Self {
        match self {
            Self::Queue => Self::History,
            Self::History => Self::Favorites,
            Self::Favorites => Self::Queue,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            Self::Queue => Self::Favorites,
            Self::History => Self::Queue,
            Self::Favorites => Self::History,
        }
    }

    pub fn from_index(idx: usize) -> Self {
        match idx {
            0 => Self::Queue,
            1 => Self::History,
            _ => Self::Favorites,
        }
    }
}

/// 播放队列条目
#[derive(Debug, Clone, PartialEq)]
pub struct PlaylistEntry {
    pub url_or_path: String,
    pub title: String,
    pub start_pts: Option<f64>,
}

impl PlaylistEntry {
    pub fn from_path_or_url(url_or_path: String, start_pts: Option<f64>) -> Self {
        let title = HistoryManager::derive_title(&url_or_path);
        Self {
            url_or_path,
            title,
            start_pts,
        }
    }
}

/// 播放列表状态管理器
pub struct PlaylistState {
    pub visible: bool,
    pub active_tab: PlaylistTab,
    pub queue: Vec<PlaylistEntry>,
    pub playing_idx: Option<usize>,

    cursor_queue: usize,
    cursor_history: usize,
    cursor_fav: usize,

    history_cache: Vec<HistoryItem>,
    favorites_cache: Vec<FavoriteItem>,
}

impl PlaylistState {
    pub fn new(queue: Vec<PlaylistEntry>, playing_idx: Option<usize>) -> Self {
        let mut state = Self {
            visible: false,
            active_tab: PlaylistTab::Queue,
            queue,
            playing_idx,
            cursor_queue: playing_idx.unwrap_or(0),
            cursor_history: 0,
            cursor_fav: 0,
            history_cache: Vec::new(),
            favorites_cache: Vec::new(),
        };
        state.refresh_caches();
        state
    }

    /// 刷新历史记录与收藏夹内存快照
    pub fn refresh_caches(&mut self) {
        self.history_cache = HistoryManager::load();
        self.favorites_cache = FavoritesManager::load();
        if self.cursor_history >= self.history_cache.len() {
            self.cursor_history = self.history_cache.len().saturating_sub(1);
        }
        if self.cursor_fav >= self.favorites_cache.len() {
            self.cursor_fav = self.favorites_cache.len().saturating_sub(1);
        }
    }

    /// 切换右侧分屏显示状态
    pub fn toggle_visible(&mut self) -> bool {
        self.visible = !self.visible;
        if self.visible {
            self.refresh_caches();
        }
        self.visible
    }

    /// 根据终端总宽度计算右侧边栏列数（不可见时返回 0）
    pub fn sidebar_width(&self, term_w: u16) -> u16 {
        if !self.visible || term_w < 60 {
            return 0;
        }
        (term_w / 3).clamp(28, 44)
    }

    pub fn switch_tab(&mut self, tab: PlaylistTab) {
        self.active_tab = tab;
        self.refresh_caches();
    }

    pub fn cycle_tab(&mut self, forward: bool) {
        self.active_tab = if forward {
            self.active_tab.next()
        } else {
            self.active_tab.prev()
        };
        self.refresh_caches();
    }

    /// 在当前激活分区内上下移动选片光标
    pub fn move_cursor(&mut self, delta: i32) {
        let len = self.active_len();
        if len == 0 {
            return;
        }
        let cur = self.active_cursor_mut();
        let next = ((*cur as i32) + delta).rem_euclid(len as i32) as usize;
        *cur = next;
    }

    fn active_len(&self) -> usize {
        match self.active_tab {
            PlaylistTab::Queue => self.queue.len(),
            PlaylistTab::History => self.history_cache.len(),
            PlaylistTab::Favorites => self.favorites_cache.len(),
        }
    }

    fn active_cursor(&self) -> usize {
        match self.active_tab {
            PlaylistTab::Queue => self.cursor_queue,
            PlaylistTab::History => self.cursor_history,
            PlaylistTab::Favorites => self.cursor_fav,
        }
    }

    fn active_cursor_mut(&mut self) -> &mut usize {
        match self.active_tab {
            PlaylistTab::Queue => &mut self.cursor_queue,
            PlaylistTab::History => &mut self.cursor_history,
            PlaylistTab::Favorites => &mut self.cursor_fav,
        }
    }

    /// 获取当前光标选中条目并准备播放；若来自历史/收藏则同步更新或加入当前列表
    pub fn activate_selected(&mut self) -> Option<(usize, PlaylistEntry)> {
        match self.active_tab {
            PlaylistTab::Queue => {
                let idx = self.cursor_queue;
                let entry = self.queue.get(idx)?.clone();
                self.playing_idx = Some(idx);
                Some((idx, entry))
            }
            PlaylistTab::History => {
                let item = self.history_cache.get(self.cursor_history)?.clone();
                let start_pts = if item.last_pts > 3.0 && item.progress_pct() < 98.0 {
                    Some(item.last_pts)
                } else {
                    None
                };
                let entry = PlaylistEntry {
                    url_or_path: item.url_or_path,
                    title: item.title,
                    start_pts,
                };
                let idx = self.upsert_and_select(entry.clone());
                Some((idx, entry))
            }
            PlaylistTab::Favorites => {
                let item = self.favorites_cache.get(self.cursor_fav)?.clone();
                let entry = PlaylistEntry {
                    url_or_path: item.url_or_path,
                    title: item.title,
                    start_pts: None,
                };
                let idx = self.upsert_and_select(entry.clone());
                Some((idx, entry))
            }
        }
    }

    /// 若条目已在当前队列中则直接定位，否则追加到队尾并设为当前播放
    fn upsert_and_select(&mut self, entry: PlaylistEntry) -> usize {
        if let Some(pos) = self
            .queue
            .iter()
            .position(|x| x.url_or_path == entry.url_or_path)
        {
            self.playing_idx = Some(pos);
            self.cursor_queue = pos;
            pos
        } else {
            self.queue.push(entry);
            let idx = self.queue.len() - 1;
            self.playing_idx = Some(idx);
            self.cursor_queue = idx;
            idx
        }
    }

    /// 获取当前列表的下一集 / 上一集（delta: +1 或 -1）
    pub fn step_track(&mut self, delta: isize) -> Option<(usize, PlaylistEntry)> {
        if self.queue.is_empty() {
            return None;
        }
        let cur = self.playing_idx.unwrap_or(0) as isize;
        let next = cur + delta;
        if next < 0 || (next as usize) >= self.queue.len() {
            return None;
        }
        let idx = next as usize;
        self.playing_idx = Some(idx);
        self.cursor_queue = idx;
        Some((idx, self.queue[idx].clone()))
    }

    /// 移除当前光标选中项（历史不支持误删，支持从当前列表与收藏夹移除）
    pub fn remove_selected(&mut self) {
        match self.active_tab {
            PlaylistTab::Queue => {
                if self.cursor_queue < self.queue.len() {
                    self.queue.remove(self.cursor_queue);
                    if let Some(pidx) = self.playing_idx {
                        if pidx == self.cursor_queue {
                            self.playing_idx = None;
                        } else if pidx > self.cursor_queue {
                            self.playing_idx = Some(pidx - 1);
                        }
                    }
                    if self.cursor_queue >= self.queue.len() {
                        self.cursor_queue = self.queue.len().saturating_sub(1);
                    }
                }
            }
            PlaylistTab::Favorites => {
                if let Some(item) = self.favorites_cache.get(self.cursor_fav).cloned() {
                    FavoritesManager::remove(&item.url_or_path);
                    self.refresh_caches();
                }
            }
            PlaylistTab::History => {}
        }
    }

    /// 获取当前正在播放（或光标选中）的视频路径用于收藏切换
    pub fn favorite_target(&self, current_url: &str) -> (String, Option<String>) {
        if self.visible {
            match self.active_tab {
                PlaylistTab::Queue => {
                    if let Some(e) = self.queue.get(self.cursor_queue) {
                        return (e.url_or_path.clone(), Some(e.title.clone()));
                    }
                }
                PlaylistTab::History => {
                    if let Some(h) = self.history_cache.get(self.cursor_history) {
                        return (h.url_or_path.clone(), Some(h.title.clone()));
                    }
                }
                PlaylistTab::Favorites => {
                    if let Some(f) = self.favorites_cache.get(self.cursor_fav) {
                        return (f.url_or_path.clone(), Some(f.title.clone()));
                    }
                }
            }
        }
        (current_url.to_string(), None)
    }

    /// 渲染右侧分屏侧边栏 ANSI 字符串（严格限定在 start_col..=term_w, 1..=term_h）
    pub fn render_sidebar(
        &self,
        term_w: u16,
        term_h: u16,
        current_url: &str,
        settings: &AppSettings,
    ) -> String {
        let side_w = self.sidebar_width(term_w) as usize;
        if side_w < 20 || term_h < 6 {
            return String::new();
        }

        let i18n = I18n(settings.language.resolve());
        let start_col = (term_w as usize) - side_w + 1;
        let inner_w = side_w.saturating_sub(2);
        let mut out = String::with_capacity(side_w * (term_h as usize) * 2);

        // 第 1 行：3 个分区 Tab 标题栏（透明毛玻璃底，仅激活 Tab 用微高亮徽章）
        let _ = write!(out, "\x1b[1;{start_col}H{C_RESET}{C_TEXT_DIM}│{C_RESET}");
        let tab_line = self.format_tabs_header(inner_w, i18n);
        out.push_str(&tab_line);
        out.push_str(C_RESET);

        // 第 2 行：状态开关提示（自动连播 + 收藏标记）
        let is_cur_fav = self
            .favorites_cache
            .iter()
            .any(|f| f.url_or_path == current_url);
        let auto_badge = match (settings.loop_mode, i18n.is_zh()) {
            (LoopMode::StopAtEnd, true) => format!("{C_TEXT_MUTED}播完停止"),
            (LoopMode::Sequential, true) => format!("{C_GREEN}顺序连播"),
            (LoopMode::LoopPlaylist, true) => format!("{C_CYAN}列表循环"),
            (LoopMode::LoopSingle, true) => format!("{C_YELLOW}单曲循环"),
            (LoopMode::StopAtEnd, false) => format!("{C_TEXT_MUTED}Stop at end"),
            (LoopMode::Sequential, false) => format!("{C_GREEN}Sequential"),
            (LoopMode::LoopPlaylist, false) => format!("{C_CYAN}Loop All"),
            (LoopMode::LoopSingle, false) => format!("{C_YELLOW}Loop One"),
        };
        let fav_color = if is_cur_fav { C_YELLOW } else { C_TEXT_MUTED };
        let fav_badge = format!("{fav_color}{}", i18n.pl_fav_badge(is_cur_fav));
        let _ = write!(
            out,
            "\x1b[2;{start_col}H{C_RESET}{C_TEXT_DIM}│{C_RESET} {auto_badge}{C_RESET} {C_TEXT_DIM}│{C_RESET} {fav_badge}{C_RESET}\x1b[K"
        );

        // 第 3 行：分割线
        let _ = write!(out, "\x1b[3;{start_col}H{C_RESET}{C_TEXT_DIM}├");
        for _ in 0..inner_w {
            out.push('─');
        }
        out.push_str(C_RESET);

        // 中间主体列表区（第 4 行 .. term_h - 2 行）
        let list_start_row = 4usize;
        let footer_rows = 2usize;
        let list_cap = (term_h as usize).saturating_sub(list_start_row - 1 + footer_rows);
        let total_items = self.active_len();
        let cursor = self.active_cursor();

        let scroll = if cursor >= list_cap && list_cap > 0 {
            cursor - list_cap + 1
        } else {
            0
        };

        for row_off in 0..list_cap {
            let row = list_start_row + row_off;
            let item_idx = scroll + row_off;
            let _ = write!(
                out,
                "\x1b[{row};{start_col}H{C_RESET}{C_TEXT_DIM}│{C_RESET}"
            );

            if item_idx < total_items {
                let is_selected = item_idx == cursor;
                let (title, is_playing, extra) = self.row_display_info(item_idx, current_url);
                let row_bg = if is_selected { C_BADGE_BG } else { "" };
                let prefix = if is_playing {
                    format!("{C_CYAN}>")
                } else if is_selected {
                    format!("{C_PURPLE}-")
                } else {
                    " ".to_string()
                };
                let title_color = if is_playing {
                    C_CYAN
                } else if is_selected {
                    C_TEXT_MAIN
                } else {
                    C_TEXT_MUTED
                };

                let max_title_w = inner_w.saturating_sub(3 + str_width(&extra));
                let short_title = truncate_to_width(&title, max_title_w.max(6));
                let used = 2 + str_width(&short_title) + str_width(&extra);
                let pad = inner_w.saturating_sub(used);

                let _ = write!(
                    out,
                    "{row_bg}{prefix} {title_color}{short_title}{C_TEXT_MUTED}{extra}"
                );
                for _ in 0..pad {
                    out.push(' ');
                }
                out.push_str(C_RESET);
            } else if row_off == 0 && total_items == 0 {
                let empty_msg = match self.active_tab {
                    PlaylistTab::Queue => i18n.pl_empty_queue(),
                    PlaylistTab::History => i18n.pl_empty_history(),
                    PlaylistTab::Favorites => i18n.pl_empty_favs(),
                };
                let short_msg = truncate_to_width(empty_msg, inner_w);
                let _ = write!(out, "{C_TEXT_MUTED}{short_msg}\x1b[K{C_RESET}");
            } else {
                let _ = write!(out, "\x1b[K{C_RESET}");
            }
        }

        // 底部两行键位说明栏（term_h - 1, term_h）
        let r_help1 = (term_h as usize).saturating_sub(1);
        let r_help2 = term_h as usize;
        let help1 = truncate_to_width(i18n.pl_help_line1(), inner_w);
        let help2 = truncate_to_width(i18n.pl_help_line2(), inner_w);
        let _ = write!(
            out,
            "\x1b[{r_help1};{start_col}H{C_RESET}{C_TEXT_DIM}│{C_PEACH}{help1}\x1b[K{C_RESET}"
        );
        let _ = write!(
            out,
            "\x1b[{r_help2};{start_col}H{C_RESET}{C_TEXT_DIM}│{C_TEXT_MUTED}{help2}\x1b[K{C_RESET}"
        );

        out
    }

    fn format_tabs_header(&self, inner_w: usize, i18n: I18n) -> String {
        let q = i18n.pl_tab_queue();
        let h = i18n.pl_tab_history();
        let f = i18n.pl_tab_favorites();
        let t1 = if self.active_tab == PlaylistTab::Queue {
            format!("{C_BADGE_BG}{C_CYAN} {q} {C_RESET}")
        } else {
            format!("{C_TEXT_MUTED} {q} {C_RESET}")
        };
        let t2 = if self.active_tab == PlaylistTab::History {
            format!("{C_BADGE_BG}{C_CYAN} {h} {C_RESET}")
        } else {
            format!("{C_TEXT_MUTED} {h} {C_RESET}")
        };
        let t3 = if self.active_tab == PlaylistTab::Favorites {
            format!("{C_BADGE_BG}{C_CYAN} {f} {C_RESET}")
        } else {
            format!("{C_TEXT_MUTED} {f} {C_RESET}")
        };
        let _ = inner_w;
        format!(" {t1}{t2}{t3}\x1b[K")
    }

    fn row_display_info(&self, idx: usize, current_url: &str) -> (String, bool, String) {
        match self.active_tab {
            PlaylistTab::Queue => {
                let item = &self.queue[idx];
                let playing = self.playing_idx == Some(idx);
                (item.title.clone(), playing, String::new())
            }
            PlaylistTab::History => {
                let item = &self.history_cache[idx];
                let playing = item.url_or_path == current_url;
                let pct = format!(" {}%", item.progress_pct().round() as u32);
                (item.title.clone(), playing, pct)
            }
            PlaylistTab::Favorites => {
                let item = &self.favorites_cache[idx];
                let playing = item.url_or_path == current_url;
                (item.title.clone(), playing, format!(" *"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_playlist_tab_cycling_and_step() {
        let q = vec![
            PlaylistEntry::from_path_or_url("/tmp/a.mp4".into(), None),
            PlaylistEntry::from_path_or_url("/tmp/b.mp4".into(), None),
        ];
        let mut ps = PlaylistState::new(q, Some(0));
        assert_eq!(ps.active_tab, PlaylistTab::Queue);
        ps.cycle_tab(true);
        assert_eq!(ps.active_tab, PlaylistTab::History);
        ps.cycle_tab(true);
        assert_eq!(ps.active_tab, PlaylistTab::Favorites);
        ps.cycle_tab(true);
        assert_eq!(ps.active_tab, PlaylistTab::Queue);

        let next = ps.step_track(1).unwrap();
        assert_eq!(next.0, 1);
        assert_eq!(next.1.url_or_path, "/tmp/b.mp4");
        assert!(ps.step_track(1).is_none());
    }
}
