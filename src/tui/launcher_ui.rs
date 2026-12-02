// 启动器纯 UI 视图层（基于 ratatui 绝对坐标布局与表格对齐，不掺杂文件 IO 与状态变更逻辑）
use crate::config::RenderMode;
use crate::i18n::I18n;
use crate::tui::history::HistoryItem;
use crate::tui::launcher::{DirEntryItem, LauncherScreen, SettingsTab};
use crate::tui::settings::AppSettings;
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Cell, Paragraph, Row, Table, TableState, Wrap};
use std::path::{Path, PathBuf};

const C_CYAN: Color = Color::Rgb(137, 220, 235);
const C_YELLOW: Color = Color::Rgb(249, 226, 175);
const C_GREEN: Color = Color::Rgb(166, 227, 161);
const C_BLUE: Color = Color::Rgb(137, 180, 250);
const C_RED: Color = Color::Rgb(243, 139, 168);
const C_TEXT: Color = Color::Rgb(205, 214, 244);
const C_MUTED: Color = Color::Rgb(127, 132, 156);
const C_BORDER: Color = Color::Rgb(69, 71, 90);
const C_SEL_BG: Color = Color::Rgb(28, 76, 112);

/// 统一启动器主视图分发入口
pub(crate) fn draw_launcher_ui(
    f: &mut Frame,
    screen: &LauncherScreen,
    settings: &AppSettings,
    status_msg: Option<&str>,
) {
    let i18n = I18n(settings.language.resolve());
    match screen {
        LauncherScreen::MainMenu { selected } => {
            draw_main_menu(f, *selected, settings, i18n);
        }
        LauncherScreen::NetworkInput { input, err_msg } => {
            draw_network_input(f, input, err_msg.as_deref(), i18n);
        }
        LauncherScreen::FileBrowser {
            current_dir,
            entries,
            selected,
            staged_queue,
            ..
        } => {
            draw_file_browser(f, current_dir, entries, *selected, staged_queue, i18n);
        }
        LauncherScreen::History {
            items, selected, ..
        } => {
            draw_history(f, items, *selected, i18n);
        }
        LauncherScreen::Settings {
            tab,
            selected,
            saved_notice,
        } => {
            draw_settings(f, *tab, *selected, *saved_notice, settings, i18n);
        }
    }

    if let Some(msg) = status_msg {
        let area = f.area();
        if area.height > 1 {
            let bar = Rect::new(area.x, area.y + area.height - 1, area.width, 1);
            f.render_widget(
                Paragraph::new(Span::styled(
                    format!(" [!] {msg}"),
                    Style::default().fg(C_RED).add_modifier(Modifier::BOLD),
                )),
                bar,
            );
        }
    }
}

fn rounded_block<'a>(title: &'a str) -> Block<'a> {
    let b = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(C_BORDER));
    if title.is_empty() {
        b
    } else {
        b.title(Span::styled(
            format!(" {title} "),
            Style::default().fg(C_CYAN).add_modifier(Modifier::BOLD),
        ))
    }
}

fn centered_rect(area: Rect, max_w: u16, height: u16) -> Rect {
    let w = area.width.saturating_sub(4).min(max_w).max(36);
    let h = area.height.min(height);
    let x = area.x + area.width.saturating_sub(w) / 2;
    let y = area.y + area.height.saturating_sub(h) / 2;
    Rect::new(x, y, w, h)
}

fn draw_main_menu(f: &mut Frame, selected: usize, settings: &AppSettings, i18n: I18n) {
    let area = f.area();
    let show_logo = area.width >= 58 && area.height >= 20;
    let logo_h = if show_logo { 8 } else { 2 };
    let card_h = 9;
    let total_h = logo_h + card_h + 3;
    let container = centered_rect(area, 74, total_h);

    let chunks = Layout::vertical([
        Constraint::Length(logo_h),
        Constraint::Length(card_h),
        Constraint::Length(3),
    ])
    .split(container);

    if show_logo {
        let logo_lines = vec![
            Line::from(Span::styled(
                "██╗   ██╗████████╗██████╗ ██╗      █████╗ ██╗   ██╗",
                Style::default().fg(C_CYAN).add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                "██║   ██║╚══██╔══╝██╔══██╗██║     ██╔══██╗╚██╗ ██╔╝",
                Style::default().fg(C_CYAN).add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                "██║   ██║   ██║   ██████╔╝██║     ███████║ ╚████╔╝ ",
                Style::default().fg(C_CYAN).add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                "╚██╗ ██╔╝   ██║   ██╔═══╝ ██║     ██╔══██║  ╚██╔╝  ",
                Style::default().fg(C_CYAN).add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                " ╚████╔╝    ██║   ██║     ███████╗██║  ██║   ██║   ",
                Style::default().fg(C_CYAN).add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                "  ╚═══╝     ╚═╝   ╚═╝     ╚══════╝╚═╝  ╚═╝   ╚═╝   ",
                Style::default().fg(C_CYAN).add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                format!(
                    "vtplay v{}  •  {}",
                    env!("CARGO_PKG_VERSION"),
                    i18n.launcher_subtitle()
                ),
                Style::default().fg(C_YELLOW),
            )),
        ];
        f.render_widget(
            Paragraph::new(logo_lines).alignment(Alignment::Center),
            chunks[0],
        );
    } else {
        let header = Paragraph::new(Line::from(vec![
            Span::styled(
                "▶ vtplay ",
                Style::default().fg(C_CYAN).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                concat!("v", env!("CARGO_PKG_VERSION")),
                Style::default().fg(C_YELLOW),
            ),
        ]))
        .alignment(Alignment::Center);
        f.render_widget(header, chunks[0]);
    }

    let options = i18n.launcher_main_options();

    let rows: Vec<Row> = options
        .iter()
        .enumerate()
        .map(|(i, (title, desc))| {
            let prefix = if i == selected { "▸ " } else { "  " };
            Row::new(vec![
                Cell::from(format!("{prefix}{title}")),
                Cell::from(*desc).style(Style::default().fg(if i == selected {
                    C_TEXT
                } else {
                    C_MUTED
                })),
            ])
        })
        .collect();

    let table = Table::new(rows, [Constraint::Length(28), Constraint::Min(16)])
        .block(rounded_block(i18n.launcher_main_menu_title()))
        .row_highlight_style(
            Style::default()
                .bg(C_SEL_BG)
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        );

    let mut state = TableState::default();
    state.select(Some(selected));
    f.render_stateful_widget(table, chunks[1], &mut state);

    let auto_scan = i18n.launcher_on_off(settings.auto_scan_dir);
    let footer = Paragraph::new(vec![
        Line::from(vec![
            Span::styled(i18n.launcher_main_footer_loop(), Style::default().fg(C_MUTED)),
            Span::styled(
                settings.loop_mode.display_name(i18n.0),
                Style::default().fg(C_GREEN).add_modifier(Modifier::BOLD),
            ),
            Span::styled(i18n.launcher_main_footer_scan(), Style::default().fg(C_MUTED)),
            Span::styled(
                auto_scan,
                Style::default().fg(C_GREEN).add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(Span::styled(
            i18n.launcher_main_footer_keys(),
            Style::default().fg(C_MUTED),
        )),
    ])
    .alignment(Alignment::Center);
    f.render_widget(footer, chunks[2]);
}

fn draw_network_input(f: &mut Frame, input: &str, err_msg: Option<&str>, i18n: I18n) {
    let area = centered_rect(f.area(), 78, 10);
    let mut lines = vec![
        Line::from(Span::styled(
            i18n.launcher_net_prompt(),
            Style::default().fg(C_MUTED),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled(
                "URL > ",
                Style::default().fg(C_CYAN).add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!("{input}_"), Style::default().fg(Color::White)),
        ]),
    ];
    if let Some(err) = err_msg {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            format!("{}{err}", i18n.launcher_net_err_prefix()),
            Style::default().fg(C_RED).add_modifier(Modifier::BOLD),
        )));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        i18n.launcher_net_keys(),
        Style::default().fg(C_MUTED),
    )));

    let p = Paragraph::new(lines)
        .block(rounded_block(i18n.launcher_net_title()))
        .wrap(Wrap { trim: false });
    f.render_widget(p, area);
}

fn draw_file_browser(
    f: &mut Frame,
    current_dir: &Path,
    entries: &[DirEntryItem],
    selected: usize,
    staged_queue: &[PathBuf],
    i18n: I18n,
) {
    let area = f.area();
    let root_chunks = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(6),
        Constraint::Length(1),
    ])
    .margin(1)
    .split(area);

    let header = Paragraph::new(Line::from(vec![
        Span::styled(
            i18n.launcher_browser_header(),
            Style::default().fg(C_CYAN).add_modifier(Modifier::BOLD),
        ),
        Span::styled(i18n.launcher_browser_path(), Style::default().fg(C_MUTED)),
        Span::styled(
            current_dir.to_string_lossy().to_string(),
            Style::default().fg(C_YELLOW),
        ),
    ]));
    f.render_widget(header, root_chunks[0]);

    let dual_pane = root_chunks[1].width >= 76;
    if dual_pane {
        let panes = Layout::horizontal([Constraint::Percentage(58), Constraint::Percentage(42)])
            .split(root_chunks[1]);
        draw_file_table(f, panes[0], entries, selected, staged_queue, i18n);
        draw_queue_panel(f, panes[1], staged_queue, i18n);
    } else {
        draw_file_table(f, root_chunks[1], entries, selected, staged_queue, i18n);
    }

    let help = Paragraph::new(Span::styled(
        i18n.launcher_browser_keys(),
        Style::default().fg(C_MUTED),
    ));
    f.render_widget(help, root_chunks[2]);
}

fn draw_file_table(
    f: &mut Frame,
    area: Rect,
    entries: &[DirEntryItem],
    selected: usize,
    staged_queue: &[PathBuf],
    i18n: I18n,
) {
    if entries.is_empty() {
        let empty = Paragraph::new(Span::styled(
            i18n.launcher_browser_empty(),
            Style::default().fg(C_MUTED),
        ))
        .block(rounded_block(i18n.launcher_browser_files_title()));
        f.render_widget(empty, area);
        return;
    }

    let rows: Vec<Row> = entries
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let is_sel = i == selected;
            let queue_pos = if !item.is_dir {
                staged_queue.iter().position(|p| p == &item.path)
            } else {
                None
            };
            let prefix = if is_sel { "▸" } else { " " };
            let marker = if let Some(pos) = queue_pos {
                format!("{prefix} [{:>2}]", pos + 1)
            } else if item.is_parent {
                format!("{prefix} [..]")
            } else if item.is_dir {
                format!("{prefix} [D] ")
            } else {
                format!("{prefix}     ")
            };

            let name_style = if is_sel {
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD)
            } else if queue_pos.is_some() {
                Style::default().fg(C_GREEN)
            } else if item.is_dir {
                Style::default().fg(C_BLUE)
            } else {
                Style::default().fg(C_TEXT)
            };

            let size_cell =
                Cell::from(Line::from(item.size_str.clone()).alignment(Alignment::Right))
                    .style(Style::default().fg(if is_sel { C_YELLOW } else { C_MUTED }));

            Row::new(vec![
                Cell::from(marker).style(Style::default().fg(if queue_pos.is_some() {
                    C_GREEN
                } else {
                    C_MUTED
                })),
                Cell::from(item.name.clone()).style(name_style),
                size_cell,
            ])
        })
        .collect();

    let table = Table::new(
        rows,
        [
            Constraint::Length(7),
            Constraint::Min(10),
            Constraint::Length(9),
        ],
    )
    .block(rounded_block(i18n.launcher_browser_files_title()))
    .row_highlight_style(Style::default().bg(C_SEL_BG).add_modifier(Modifier::BOLD));

    let mut state = TableState::default();
    state.select(Some(selected.min(entries.len().saturating_sub(1))));
    f.render_stateful_widget(table, area, &mut state);
}

fn draw_queue_panel(f: &mut Frame, area: Rect, staged_queue: &[PathBuf], i18n: I18n) {
    let title = i18n.launcher_queue_title(staged_queue.len());
    let block = rounded_block(&title);
    let inner = block.inner(area);
    f.render_widget(block, area);

    if inner.height < 2 {
        return;
    }
    let chunks = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).split(inner);

    if staged_queue.is_empty() {
        f.render_widget(
            Paragraph::new(Span::styled(
                i18n.launcher_queue_empty(),
                Style::default().fg(C_MUTED),
            )),
            chunks[0],
        );
    } else {
        let rows: Vec<Row> = staged_queue
            .iter()
            .enumerate()
            .map(|(idx, p)| {
                let fname = p.file_name().and_then(|s| s.to_str()).unwrap_or("unknown");
                Row::new(vec![
                    Cell::from(format!("{:>2}.", idx + 1)).style(Style::default().fg(C_MUTED)),
                    Cell::from(fname.to_string()).style(Style::default().fg(C_GREEN)),
                ])
            })
            .collect();
        let table = Table::new(rows, [Constraint::Length(4), Constraint::Min(8)]);
        f.render_widget(table, chunks[0]);
    }

    f.render_widget(
        Paragraph::new(Span::styled(
            i18n.launcher_queue_keys(),
            Style::default().fg(C_CYAN),
        )),
        chunks[1],
    );
}

fn draw_history(f: &mut Frame, items: &[HistoryItem], selected: usize, i18n: I18n) {
    let area = f.area();
    let chunks = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(6),
        Constraint::Length(1),
    ])
    .margin(1)
    .split(area);

    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                i18n.launcher_history_header(),
                Style::default().fg(C_CYAN).add_modifier(Modifier::BOLD),
            ),
            Span::styled(i18n.launcher_history_hint(), Style::default().fg(C_MUTED)),
        ])),
        chunks[0],
    );

    if items.is_empty() {
        f.render_widget(
            Paragraph::new(Span::styled(
                i18n.launcher_history_empty(),
                Style::default().fg(C_MUTED),
            ))
            .block(rounded_block(i18n.launcher_history_title())),
            chunks[1],
        );
    } else {
        let rows: Vec<Row> = items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let is_sel = i == selected;
                let prefix = if is_sel { "▸" } else { " " };
                let tag = if item.url_or_path.starts_with("http") {
                    "[NET]"
                } else {
                    "[FILE]"
                };
                let progress = format!(
                    "{}/{} ({:.0}%)",
                    HistoryItem::format_duration(item.last_pts),
                    HistoryItem::format_duration(item.total_secs),
                    item.progress_pct()
                );
                Row::new(vec![
                    Cell::from(format!("{prefix} [{}]", i + 1)),
                    Cell::from(tag).style(Style::default().fg(C_BLUE)),
                    Cell::from(item.title.clone()),
                    Cell::from(Line::from(progress).alignment(Alignment::Right))
                        .style(Style::default().fg(C_YELLOW)),
                    Cell::from(
                        Line::from(item.format_relative_time(i18n.0)).alignment(Alignment::Right),
                    )
                    .style(Style::default().fg(C_MUTED)),
                ])
            })
            .collect();

        let table = Table::new(
            rows,
            [
                Constraint::Length(6),
                Constraint::Length(7),
                Constraint::Min(14),
                Constraint::Length(20),
                Constraint::Length(10),
            ],
        )
        .block(rounded_block(i18n.launcher_history_title()))
        .row_highlight_style(
            Style::default()
                .bg(C_SEL_BG)
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        );

        let mut state = TableState::default();
        state.select(Some(selected.min(items.len().saturating_sub(1))));
        f.render_stateful_widget(table, chunks[1], &mut state);
    }

    f.render_widget(
        Paragraph::new(Span::styled(
            i18n.launcher_history_keys(),
            Style::default().fg(C_MUTED),
        )),
        chunks[2],
    );
}

fn draw_settings(
    f: &mut Frame,
    tab: SettingsTab,
    selected: usize,
    saved_notice: bool,
    settings: &AppSettings,
    i18n: I18n,
) {
    let area = centered_rect(f.area(), 86, 24);
    let chunks = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(12),
        Constraint::Length(2),
    ])
    .split(area);

    let cfg_path = AppSettings::config_path()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| "~/.config/vtplay/config.toml".to_string());
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                i18n.launcher_settings_header(),
                Style::default().fg(C_CYAN).add_modifier(Modifier::BOLD),
            ),
            Span::styled(cfg_path, Style::default().fg(C_MUTED)),
        ])),
        chunks[0],
    );

    let (p_style, k_style) = match tab {
        SettingsTab::Player => (
            Style::default()
                .fg(Color::Black)
                .bg(C_CYAN)
                .add_modifier(Modifier::BOLD),
            Style::default().fg(C_MUTED),
        ),
        SettingsTab::Keys => (
            Style::default().fg(C_MUTED),
            Style::default()
                .fg(Color::Black)
                .bg(C_CYAN)
                .add_modifier(Modifier::BOLD),
        ),
    };
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(format!(" [1] {} ", i18n.tr("launcher.settings_tab_player")), p_style),
            Span::raw("  "),
            Span::styled(format!(" [2] {} ", i18n.tr("launcher.settings_tab_keys")), k_style),
        ])),
        chunks[1],
    );

    match tab {
        SettingsTab::Player => draw_player_settings_table(f, chunks[2], selected, settings, i18n),
        SettingsTab::Keys => draw_key_settings_table(f, chunks[2], selected, settings, i18n),
    }

    let notice = if let Some(w) = settings.config_warnings.first() {
        Line::from(Span::styled(
            format!("! {w}"),
            Style::default().fg(C_YELLOW),
        ))
    } else if saved_notice {
        Line::from(Span::styled(
            i18n.launcher_settings_saved(),
            Style::default().fg(C_GREEN),
        ))
    } else {
        Line::from("")
    };
    let help = Line::from(Span::styled(
        i18n.launcher_settings_keys(),
        Style::default().fg(C_MUTED),
    ));
    f.render_widget(Paragraph::new(vec![notice, help]), chunks[3]);
}

fn draw_player_settings_table(
    f: &mut Frame,
    area: Rect,
    selected: usize,
    settings: &AppSettings,
    i18n: I18n,
) {
    let mode_lbl = match settings.default_render_mode {
        RenderMode::Auto => i18n.tr("launcher.mode_auto"),
        RenderMode::Kitty => i18n.tr("launcher.mode_kitty"),
        RenderMode::Sixel => i18n.tr("launcher.mode_sixel"),
        RenderMode::Sextant => i18n.tr("launcher.mode_sextant"),
        RenderMode::HalfBlock => i18n.tr("launcher.mode_halfblock"),
        RenderMode::Braille => i18n.tr("launcher.mode_braille"),
        RenderMode::Ascii => i18n.tr("launcher.mode_ascii"),
    };
    let vol_pct = (settings.default_volume * 100.0).round() as u32;
    let max_fps_val = if settings.max_fps == 0 {
        i18n.tr("launcher.max_fps_unlimited").to_string()
    } else {
        format!("{} fps", settings.max_fps)
    };
    let labels = i18n.launcher_settings_labels();
    let values = [
        settings.loop_mode.display_name(i18n.0).to_string(),
        i18n.launcher_on_off(settings.auto_scan_dir).to_string(),
        mode_lbl.to_string(),
        settings.hwdec.display_name(i18n.0).to_string(),
        format!("{} MB", settings.cache_mb),
        format!("{} MB", settings.back_cache_mb),
        format!("{vol_pct}%"),
        format!("{}°", settings.default_rotation),
        i18n.launcher_on_off(settings.default_flip_h).to_string(),
        i18n.launcher_on_off(settings.default_flip_v).to_string(),
        i18n.launcher_on_off(settings.reset_transform_on_next)
            .to_string(),
        max_fps_val,
        i18n.launcher_on_off(settings.sub_enabled).to_string(),
        format!("{:.0} px", settings.sub_font_size),
        format!("{:.0} px", settings.osd_font_size),
        settings.osd_position.display_name(i18n.0).to_string(),
        i18n.launcher_on_off(settings.osd_bar).to_string(),
        i18n.launcher_on_off(settings.osd_seek_percent).to_string(),
        settings.language.display_name(i18n.0).to_string(),
        i18n.launcher_save_hint().to_string(),
    ];

    let rows: Vec<Row> = labels
        .iter()
        .zip(values.iter())
        .enumerate()
        .map(|(i, (label, val))| {
            let prefix = if i == selected { "▸ " } else { "  " };
            Row::new(vec![
                Cell::from(format!("{prefix}{label}")),
                Cell::from(val.clone()).style(Style::default().fg(if i == selected {
                    C_YELLOW
                } else {
                    C_GREEN
                })),
            ])
        })
        .collect();

    let table = Table::new(rows, [Constraint::Length(30), Constraint::Min(18)])
        .block(rounded_block(i18n.launcher_settings_title()))
        .row_highlight_style(
            Style::default()
                .bg(C_SEL_BG)
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        );

    let mut state = TableState::default();
    state.select(Some(selected.min(labels.len().saturating_sub(1))));
    f.render_stateful_widget(table, area, &mut state);
}

fn draw_key_settings_table(
    f: &mut Frame,
    area: Rect,
    selected: usize,
    settings: &AppSettings,
    i18n: I18n,
) {
    let mut pairs: Vec<(String, String, bool)> = vec![
        (
            i18n.tr("launcher.set_speed_step").to_string(),
            format!("{:.2}x", settings.speed_step),
            true,
        ),
        (
            i18n.tr("launcher.set_sub_delay_step").to_string(),
            format!("{:.0} ms", settings.sub_delay_step * 1000.0),
            true,
        ),
        (
            i18n.tr("launcher.set_reset_keys").to_string(),
            i18n.tr("launcher.set_reset_keys_hint").to_string(),
            true,
        ),
    ];

    for (key_lbl, desc) in settings.keymap.help_rows(i18n.0) {
        pairs.push((key_lbl, desc, false));
    }

    let total = pairs.len();
    let rows: Vec<Row> = pairs
        .into_iter()
        .enumerate()
        .map(|(i, (left, right, editable))| {
            let prefix = if i == selected { "▸ " } else { "  " };
            let right_color = if i == selected {
                C_YELLOW
            } else if editable {
                C_GREEN
            } else {
                C_CYAN
            };
            Row::new(vec![
                Cell::from(format!("{prefix}{left}")),
                Cell::from(right).style(Style::default().fg(right_color)),
            ])
        })
        .collect();

    let table = Table::new(rows, [Constraint::Length(30), Constraint::Min(18)])
        .block(rounded_block(i18n.tr("launcher.settings_keys_title")))
        .row_highlight_style(
            Style::default()
                .bg(C_SEL_BG)
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        );

    let mut state = TableState::default();
    state.select(Some(selected.min(total.saturating_sub(1))));
    f.render_stateful_widget(table, area, &mut state);
}
