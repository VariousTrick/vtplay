// 右侧分屏 / 窄屏自适应三分区播放列表（当前列表 / 历史记录 / 收藏夹）状态管理与渲染组件
use crate::i18n::{I18n, Lang};
use crate::tui::history::{HistoryItem, HistoryManager};
use crate::tui::osd::{
    C_BADGE_BG, C_BAR_BG, C_CYAN, C_GREEN, C_PURPLE, C_RESET, C_TEXT_DIM, C_TEXT_MAIN,
    C_TEXT_MUTED, C_YELLOW,
};
use crate::tui::settings::{AppSettings, FavoriteItem, FavoritesManager, LoopMode};
use crate::tui::text_width::{str_width, truncate_to_width};
use std::fmt::Write as FmtWrite;

/// 宽屏分栏阈值（小于此宽度自动切换为居中悬浮卡片，避免小终端下完全无法显示）
const SIDEBAR_MIN_TERM_W: u16 = 68;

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

/// 脏标记缓存键：宽屏分栏下状态未变时直接跳过终端写入，窄屏浮层直接复用已格式化 ANSI
#[derive(Debug, Clone, PartialEq, Eq)]
struct PlaylistRenderKey {
    active_tab: PlaylistTab,
    cursor: usize,
    playing_idx: Option<usize>,
    queue_len: usize,
    history_len: usize,
    fav_len: usize,
    loop_mode: LoopMode,
    is_cur_fav: bool,
    term_w: u16,
    term_h: u16,
    lang: Lang,
    current_url: String,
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
    render_cache: Option<(PlaylistRenderKey, String)>,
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
            render_cache: None,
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
        self.invalidate_cache();
    }

    pub fn invalidate_cache(&mut self) {
        self.render_cache = None;
    }

    /// 切换播放列表开关
    pub fn toggle_visible(&mut self) -> bool {
        self.visible = !self.visible;
        if self.visible {
            self.refresh_caches();
        } else {
            self.invalidate_cache();
        }
        self.visible
    }

    /// 根据终端总宽度计算右侧分栏列数（窄终端返回 0，自动改为居中浮层不挤压视频）
    pub fn sidebar_width(&self, term_w: u16) -> u16 {
        if !self.visible || term_w < SIDEBAR_MIN_TERM_W {
            return 0;
        }
        ((term_w as u32 * 30) / 100).clamp(26, 42) as u16
    }

    pub fn is_narrow_overlay(&self, term_w: u16, term_h: u16) -> bool {
        self.visible && (term_w < SIDEBAR_MIN_TERM_W || term_h < 12)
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
        self.invalidate_cache();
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
        let res = match self.active_tab {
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
        };
        self.invalidate_cache();
        res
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
        self.invalidate_cache();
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
        self.invalidate_cache();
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

    /// 按脏标记缓存渲染（宽屏分栏下状态未变返回 None 零重绘；窄屏浮层复用缓存 ANSI 字符串）
    pub fn render_if_needed(
        &mut self,
        term_w: u16,
        term_h: u16,
        current_url: &str,
        settings: &AppSettings,
    ) -> Option<&str> {
        if !self.visible {
            return None;
        }
        let lang = settings.language.resolve();
        let is_cur_fav = self
            .favorites_cache
            .iter()
            .any(|f| f.url_or_path == current_url);
        let key = PlaylistRenderKey {
            active_tab: self.active_tab,
            cursor: self.active_cursor(),
            playing_idx: self.playing_idx,
            queue_len: self.queue.len(),
            history_len: self.history_cache.len(),
            fav_len: self.favorites_cache.len(),
            loop_mode: settings.loop_mode,
            is_cur_fav,
            term_w,
            term_h,
            lang,
            current_url: current_url.to_string(),
        };

        let narrow = self.is_narrow_overlay(term_w, term_h);
        if let Some((ref cached_key, _)) = self.render_cache {
            if *cached_key == key {
                return if narrow {
                    self.render_cache.as_ref().map(|(_, s)| s.as_str())
                } else {
                    None
                };
            }
        }

        let rendered = self.render_sidebar(term_w, term_h, current_url, settings);
        self.render_cache = Some((key, rendered));
        self.render_cache.as_ref().map(|(_, s)| s.as_str())
    }

    /// 渲染播放列表（宽屏走右侧简洁分栏；窄屏自动降级为圆角居中浮层，不丢失显示）
    pub fn render_sidebar(
        &self,
        term_w: u16,
        term_h: u16,
        current_url: &str,
        settings: &AppSettings,
    ) -> String {
        if self.is_narrow_overlay(term_w, term_h) {
            return self.render_centered_overlay(term_w, term_h, current_url, settings);
        }

        let side_w = self.sidebar_width(term_w) as usize;
        if side_w < 20 || term_h < 7 {
            return String::new();
        }

        let i18n = I18n(settings.language.resolve());
        let start_col = (term_w as usize) - side_w + 1;
        let inner_w = side_w.saturating_sub(1);
        let mut out = String::with_capacity(side_w * (term_h as usize) * 2);

        // 第 1 行：顶部留白呼吸空间
        let _ = write!(
            out,
            "\x1b[1;{start_col}H{C_RESET}{C_TEXT_DIM}│\x1b[K{C_RESET}"
        );

        // 第 2 行：单行头部（左侧 Tab + 右侧紧凑连播状态）
        let _ = write!(out, "\x1b[2;{start_col}H{C_RESET}{C_TEXT_DIM}│{C_RESET}");
        out.push_str(&self.format_header_line(inner_w, settings.loop_mode, i18n, C_RESET));
        out.push_str("\x1b[K");
        out.push_str(C_RESET);

        // 第 3 行：空行分隔头部与内容（替代生硬的横线）
        let _ = write!(
            out,
            "\x1b[3;{start_col}H{C_RESET}{C_TEXT_DIM}│\x1b[K{C_RESET}"
        );

        // 主体列表区（第 4 行 .. term_h - 2）
        let list_start_row = 4usize;
        let footer_rows = 2usize;
        let list_cap = (term_h as usize).saturating_sub(list_start_row - 1 + footer_rows);
        let total_items = self.active_len();
        let cursor = self.active_cursor();
        let scroll = compute_scroll(cursor, list_cap);

        for row_off in 0..list_cap {
            let row = list_start_row + row_off;
            let item_idx = scroll + row_off;
            let _ = write!(
                out,
                "\x1b[{row};{start_col}H{C_RESET}{C_TEXT_DIM}│{C_RESET}"
            );
            self.write_list_row(
                &mut out,
                item_idx,
                row_off,
                total_items,
                cursor,
                inner_w,
                "",
                current_url,
                i18n,
            );
            out.push_str("\x1b[K");
            out.push_str(C_RESET);
        }

        // 底部留白行 + 单行低调暗灰提示
        let r_blank = (term_h as usize).saturating_sub(1);
        let r_help = term_h as usize;
        let _ = write!(
            out,
            "\x1b[{r_blank};{start_col}H{C_RESET}{C_TEXT_DIM}│\x1b[K{C_RESET}"
        );
        let hint_raw = if inner_w >= 32 {
            i18n.pl_help_compact()
        } else {
            i18n.pl_help_narrow()
        };
        let hint = truncate_to_width(hint_raw, inner_w.saturating_sub(3));
        let _ = write!(
            out,
            "\x1b[{r_help};{start_col}H{C_RESET}{C_TEXT_DIM}│  {hint}\x1b[K{C_RESET}"
        );

        out
    }

    /// 窄终端自适应居中圆角悬浮卡片（不压缩视频宽度，小窗口下仍完整可用）
    fn render_centered_overlay(
        &self,
        term_w: u16,
        term_h: u16,
        current_url: &str,
        settings: &AppSettings,
    ) -> String {
        if term_w < 24 || term_h < 7 {
            return String::new();
        }
        let i18n = I18n(settings.language.resolve());
        let box_w = (term_w as usize).saturating_sub(4).clamp(22, 56);
        let box_h = ((term_h as usize) * 3 / 4).clamp(7, (term_h as usize).saturating_sub(2));
        let start_col = (term_w as usize).saturating_sub(box_w) / 2 + 1;
        let start_row = (term_h as usize).saturating_sub(box_h) / 2 + 1;
        let inner_w = box_w.saturating_sub(2);
        let mut out = String::with_capacity(box_w * box_h * 2);

        // 顶部圆角边框
        let _ = write!(out, "\x1b[{start_row};{start_col}H{C_BAR_BG}{C_TEXT_DIM}╭");
        for _ in 0..inner_w {
            out.push('─');
        }
        out.push_str("╮");
        out.push_str(C_RESET);

        // 头部行（Tab + 状态，先铺满背景底色再绘制头部胶囊）
        let header_row = start_row + 1;
        let _ = write!(
            out,
            "\x1b[{header_row};{start_col}H{C_BAR_BG}{C_TEXT_DIM}│{pad}│\x1b[{header_row};{}H",
            start_col + 1,
            pad = " ".repeat(inner_w)
        );
        out.push_str(&self.format_header_line(inner_w, settings.loop_mode, i18n, C_BAR_BG));
        out.push_str(C_RESET);

        // 空行隔开头部
        let sep_row = start_row + 2;
        let _ = write!(
            out,
            "\x1b[{sep_row};{start_col}H{C_BAR_BG}{C_TEXT_DIM}│{pad}│{C_RESET}",
            pad = " ".repeat(inner_w)
        );

        // 主体列表
        let list_cap = box_h.saturating_sub(5);
        let total_items = self.active_len();
        let cursor = self.active_cursor();
        let scroll = compute_scroll(cursor, list_cap);

        for row_off in 0..list_cap {
            let row = start_row + 3 + row_off;
            let item_idx = scroll + row_off;
            let _ = write!(
                out,
                "\x1b[{row};{start_col}H{C_BAR_BG}{C_TEXT_DIM}│{C_RESET}{C_BAR_BG}"
            );
            self.write_list_row(
                &mut out,
                item_idx,
                row_off,
                total_items,
                cursor,
                inner_w,
                C_BAR_BG,
                current_url,
                i18n,
            );
            let _ = write!(
                out,
                "\x1b[{row};{}H{C_BAR_BG}{C_TEXT_DIM}│{C_RESET}",
                start_col + box_w - 1
            );
        }

        // 底部暗灰提示行
        let hint_row = start_row + box_h - 2;
        let hint_raw = if inner_w >= 34 {
            i18n.pl_help_compact()
        } else {
            i18n.pl_help_narrow()
        };
        let hint = truncate_to_width(hint_raw, inner_w.saturating_sub(3));
        let pad_after = inner_w.saturating_sub(2 + str_width(&hint));
        let _ = write!(
            out,
            "\x1b[{hint_row};{start_col}H{C_BAR_BG}{C_TEXT_DIM}│  {hint}{spaces}│{C_RESET}",
            spaces = " ".repeat(pad_after)
        );

        // 底部圆角边框
        let bot_row = start_row + box_h - 1;
        let _ = write!(out, "\x1b[{bot_row};{start_col}H{C_BAR_BG}{C_TEXT_DIM}╰");
        for _ in 0..inner_w {
            out.push('─');
        }
        out.push_str("╯");
        out.push_str(C_RESET);

        out
    }

    #[allow(clippy::too_many_arguments)]
    fn write_list_row(
        &self,
        out: &mut String,
        item_idx: usize,
        row_off: usize,
        total_items: usize,
        cursor: usize,
        inner_w: usize,
        base_bg: &str,
        current_url: &str,
        i18n: I18n,
    ) {
        if item_idx >= total_items {
            if row_off == 0 && total_items == 0 {
                let empty_msg = match self.active_tab {
                    PlaylistTab::Queue => i18n.pl_empty_queue(),
                    PlaylistTab::History => i18n.pl_empty_history(),
                    PlaylistTab::Favorites => i18n.pl_empty_favs(),
                };
                let short_msg = truncate_to_width(empty_msg, inner_w.saturating_sub(2));
                let pad = inner_w.saturating_sub(1 + str_width(&short_msg));
                let _ = write!(
                    out,
                    "{base_bg} {C_TEXT_MUTED}{short_msg}{spaces}",
                    spaces = " ".repeat(pad)
                );
            } else {
                out.push_str(base_bg);
                for _ in 0..inner_w {
                    out.push(' ');
                }
            }
            return;
        }

        let is_selected = item_idx == cursor;
        let (title, is_playing, extra) = self.row_display_info(item_idx, current_url);

        // 左右各留 1 格呼吸空间，高亮条不死贴边框；正在播放使用纯 ASCII `>`（零缺字风险）
        let content_w = inner_w.saturating_sub(2);
        let row_bg = if is_selected { C_BADGE_BG } else { base_bg };
        let bar = if is_selected {
            if is_playing {
                format!("{C_CYAN}|")
            } else {
                format!("{C_PURPLE}|")
            }
        } else {
            " ".to_string()
        };
        let play_mark = if is_playing {
            format!("{C_CYAN}>")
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

        let extra_w = str_width(&extra);
        let max_title_w = content_w.saturating_sub(4 + extra_w).max(6);
        let short_title = truncate_to_width(&title, max_title_w);
        let used = 3 + str_width(&short_title) + extra_w;
        let inner_pad = content_w.saturating_sub(used);

        let _ = write!(
            out,
            "{base_bg} {row_bg}{bar}{play_mark} {title_color}{short_title}{C_TEXT_MUTED}{extra}{spaces}{base_bg} ",
            spaces = " ".repeat(inner_pad)
        );
    }

    fn format_header_line(
        &self,
        inner_w: usize,
        loop_mode: LoopMode,
        i18n: I18n,
        base_bg: &str,
    ) -> String {
        let q = i18n.pl_tab_queue();
        let h = i18n.pl_tab_history();
        let f = i18n.pl_tab_favorites();
        let tab_pill = |active: bool, label: &str| -> String {
            if active {
                format!("{C_BADGE_BG}{C_CYAN} {label} {C_RESET}{base_bg}")
            } else {
                format!("{base_bg}{C_TEXT_MUTED} {label} {C_RESET}{base_bg}")
            }
        };
        let t1 = tab_pill(self.active_tab == PlaylistTab::Queue, q);
        let t2 = tab_pill(self.active_tab == PlaylistTab::History, h);
        let t3 = tab_pill(self.active_tab == PlaylistTab::Favorites, f);
        let left_w = 2 + str_width(q) + str_width(h) + str_width(f) + 6;

        let (loop_short, loop_color) = match loop_mode {
            LoopMode::StopAtEnd => (i18n.tr("pl.loop_short_stop"), C_TEXT_MUTED),
            LoopMode::Sequential => (i18n.tr("pl.loop_short_seq"), C_GREEN),
            LoopMode::LoopPlaylist => (i18n.tr("pl.loop_short_all"), C_CYAN),
            LoopMode::LoopSingle => (i18n.tr("pl.loop_short_one"), C_YELLOW),
        };
        let badge_w = str_width(loop_short) + 3;
        if inner_w >= left_w + badge_w + 1 {
            let gap = inner_w.saturating_sub(left_w + badge_w + 1);
            format!(
                "{base_bg}  {t1}{t2}{t3}{spaces}{loop_color}[{loop_short}]{C_RESET}{base_bg} ",
                spaces = " ".repeat(gap)
            )
        } else {
            format!("{base_bg}  {t1}{t2}{t3}")
        }
    }

    fn row_display_info(&self, idx: usize, current_url: &str) -> (String, bool, String) {
        match self.active_tab {
            PlaylistTab::Queue => {
                let item = &self.queue[idx];
                let playing = self.playing_idx == Some(idx);
                let is_fav = self
                    .favorites_cache
                    .iter()
                    .any(|f| f.url_or_path == item.url_or_path);
                let extra = if is_fav {
                    " *".to_string()
                } else {
                    String::new()
                };
                (item.title.clone(), playing, extra)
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
                (item.title.clone(), playing, " *".to_string())
            }
        }
    }
}

fn compute_scroll(cursor: usize, list_cap: usize) -> usize {
    if cursor >= list_cap && list_cap > 0 {
        cursor - list_cap + 1
    } else {
        0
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

    #[test]
    fn test_responsive_narrow_overlay_and_dirty_cache() {
        let q = vec![
            PlaylistEntry::from_path_or_url("/tmp/demo_video.mp4".into(), None),
        ];
        let mut ps = PlaylistState::new(q, Some(0));
        ps.visible = true;
        let settings = AppSettings::default();

        // 窄终端下 sidebar_width 返回 0 不挤压视频，但仍渲染居中圆角浮层
        assert_eq!(ps.sidebar_width(50), 0);
        assert!(ps.is_narrow_overlay(50, 20));
        let narrow_out = ps.render_sidebar(50, 20, "/tmp/demo_video.mp4", &settings);
        assert!(narrow_out.contains("╭"));
        assert!(narrow_out.contains("demo_video.mp4"));
        assert!(!narrow_out.contains('▶'));

        // 宽终端下返回侧栏宽度，且状态未变时第二次 render_if_needed 返回 None 零重绘
        assert!(ps.sidebar_width(120) >= 26);
        let first = ps.render_if_needed(120, 36, "/tmp/demo_video.mp4", &settings);
        assert!(first.is_some());
        let second = ps.render_if_needed(120, 36, "/tmp/demo_video.mp4", &settings);
        assert!(second.is_none());
    }
}
