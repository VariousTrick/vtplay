// 启动器纯 UI 视图层（基于 ratatui 绝对坐标布局与表格对齐，不掺杂文件 IO 与状态变更逻辑）
use crate::config::RenderMode;
use crate::tui::history::HistoryItem;
use crate::tui::launcher::{DirEntryItem, LauncherScreen};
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
    match screen {
        LauncherScreen::MainMenu { selected } => {
            draw_main_menu(f, *selected, settings);
        }
        LauncherScreen::NetworkInput { input, err_msg } => {
            draw_network_input(f, input, err_msg.as_deref());
        }
        LauncherScreen::FileBrowser {
            current_dir,
            entries,
            selected,
            staged_queue,
            ..
        } => {
            draw_file_browser(f, current_dir, entries, *selected, staged_queue);
        }
        LauncherScreen::History {
            items, selected, ..
        } => {
            draw_history(f, items, *selected);
        }
        LauncherScreen::Settings {
            selected,
            saved_notice,
        } => {
            draw_settings(f, *selected, *saved_notice, settings);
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

fn draw_main_menu(f: &mut Frame, selected: usize, settings: &AppSettings) {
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
                concat!("vtplay v", env!("CARGO_PKG_VERSION"), "  •  终端媒体播放器"),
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

    let options = [
        ("[1] 播放网络流媒体", "HTTP / HTTPS / RTSP / RTMP 直链"),
        ("[2] 浏览本地媒体文件", "目录选片与待播队列管理"),
        ("[3] 最近播放历史记录", "断点续播与历史管理"),
        (
            "[4] 播放器设置与配置",
            "连播 / 渲染模式 / 音量 / config.toml",
        ),
        ("[5] 退出播放器", "退出 vtplay"),
    ];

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

    let table = Table::new(rows, [Constraint::Length(24), Constraint::Min(16)])
        .block(rounded_block("主菜单"))
        .row_highlight_style(
            Style::default()
                .bg(C_SEL_BG)
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        );

    let mut state = TableState::default();
    state.select(Some(selected));
    f.render_stateful_widget(table, chunks[1], &mut state);

    let auto_scan = if settings.auto_scan_dir { "开" } else { "关" };
    let footer = Paragraph::new(vec![
        Line::from(vec![
            Span::styled("[a] 连播: ", Style::default().fg(C_MUTED)),
            Span::styled(
                settings.loop_mode.display_name(),
                Style::default().fg(C_GREEN).add_modifier(Modifier::BOLD),
            ),
            Span::styled("   [s] 自动扫同目录: ", Style::default().fg(C_MUTED)),
            Span::styled(
                auto_scan,
                Style::default().fg(C_GREEN).add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(Span::styled(
            "[↑/↓ j/k] 选择   [Enter] 确认   [1-5] 直达   [q/Esc] 退出",
            Style::default().fg(C_MUTED),
        )),
    ])
    .alignment(Alignment::Center);
    f.render_widget(footer, chunks[2]);
}

fn draw_network_input(f: &mut Frame, input: &str, err_msg: Option<&str>) {
    let area = centered_rect(f.area(), 78, 10);
    let mut lines = vec![
        Line::from(Span::styled(
            "支持 HTTP / HTTPS / RTSP / RTMP 直链，按 Enter 开播：",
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
            format!("错误: {err}"),
            Style::default().fg(C_RED).add_modifier(Modifier::BOLD),
        )));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "[Enter] 确认播放   [Ctrl+U] 清空   [Esc] 返回主菜单",
        Style::default().fg(C_MUTED),
    )));

    let p = Paragraph::new(lines)
        .block(rounded_block("播放网络流媒体"))
        .wrap(Wrap { trim: false });
    f.render_widget(p, area);
}

fn draw_file_browser(
    f: &mut Frame,
    current_dir: &Path,
    entries: &[DirEntryItem],
    selected: usize,
    staged_queue: &[PathBuf],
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
            "本地媒体浏览器  ",
            Style::default().fg(C_CYAN).add_modifier(Modifier::BOLD),
        ),
        Span::styled("路径: ", Style::default().fg(C_MUTED)),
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
        draw_file_table(f, panes[0], entries, selected, staged_queue);
        draw_queue_panel(f, panes[1], staged_queue);
    } else {
        draw_file_table(f, root_chunks[1], entries, selected, staged_queue);
    }

    let help = Paragraph::new(Span::styled(
        "[↑/↓] 移动  [Space/+] 加入队列  [-/d/Del] 移出  [a] 整目录加入  [c] 清空  [Enter/p] 播放  [Backspace/←] 上级  [Esc] 返回",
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
) {
    if entries.is_empty() {
        let empty = Paragraph::new(Span::styled(
            " (当前目录无支持的媒体文件)",
            Style::default().fg(C_MUTED),
        ))
        .block(rounded_block("文件列表"));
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
    .block(rounded_block("文件列表"))
    .row_highlight_style(Style::default().bg(C_SEL_BG).add_modifier(Modifier::BOLD));

    let mut state = TableState::default();
    state.select(Some(selected.min(entries.len().saturating_sub(1))));
    f.render_stateful_widget(table, area, &mut state);
}

fn draw_queue_panel(f: &mut Frame, area: Rect, staged_queue: &[PathBuf]) {
    let title = format!("待播队列 ({})", staged_queue.len());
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
                " (按 Space 或 + 加入文件)",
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
            " [+ 加入] [- 移出] [c 清空] [▶ Enter]",
            Style::default().fg(C_CYAN),
        )),
        chunks[1],
    );
}

fn draw_history(f: &mut Frame, items: &[HistoryItem], selected: usize) {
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
                "最近播放历史记录  ",
                Style::default().fg(C_CYAN).add_modifier(Modifier::BOLD),
            ),
            Span::styled("(按 Enter 断点续播)", Style::default().fg(C_MUTED)),
        ])),
        chunks[0],
    );

    if items.is_empty() {
        f.render_widget(
            Paragraph::new(Span::styled(
                " (暂无播放历史记录)",
                Style::default().fg(C_MUTED),
            ))
            .block(rounded_block("历史记录")),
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
                    Cell::from(Line::from(item.format_relative_time()).alignment(Alignment::Right))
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
        .block(rounded_block("历史记录"))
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
            "[Enter] 断点续播   [d] 删除此项   [c] 清空历史   [Esc] 返回主菜单",
            Style::default().fg(C_MUTED),
        )),
        chunks[2],
    );
}

fn draw_settings(f: &mut Frame, selected: usize, saved_notice: bool, settings: &AppSettings) {
    let area = centered_rect(f.area(), 84, 21);
    let chunks = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(15),
        Constraint::Length(2),
    ])
    .split(area);

    let cfg_path = AppSettings::config_path()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| "~/.config/vtplay/config.toml".to_string());
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                "播放器设置  ",
                Style::default().fg(C_CYAN).add_modifier(Modifier::BOLD),
            ),
            Span::styled(cfg_path, Style::default().fg(C_MUTED)),
        ])),
        chunks[0],
    );

    let mode_lbl = match settings.default_render_mode {
        RenderMode::Auto => "Auto (自动侦测)",
        RenderMode::Kitty => "Kitty (图形协议)",
        RenderMode::Sixel => "Sixel (216色像素)",
        RenderMode::Sextant => "Sextant (2×3 六分块)",
        RenderMode::HalfBlock => "HalfBlock (真彩半块)",
        RenderMode::Braille => "Braille (2×4 盲文)",
        RenderMode::Ascii => "ASCII",
    };
    let vol_pct = (settings.default_volume * 100.0).round() as u32;

    let items = [
        (
            "列表循环模式",
            settings.loop_mode.display_name().to_string(),
        ),
        (
            "单播自动扫同目录",
            if settings.auto_scan_dir {
                "开启"
            } else {
                "关闭"
            }
            .to_string(),
        ),
        ("默认视频渲染模式", mode_lbl.to_string()),
        (
            "硬件解码 (--hwdec)",
            settings.hwdec.display_name().to_string(),
        ),
        ("网络前向缓存 (←/→)", format!("{} MB", settings.cache_mb)),
        (
            "视频回看缓存 (←/→)",
            format!("{} MB", settings.back_cache_mb),
        ),
        ("默认启动音量 (←/→)", format!("{vol_pct}%")),
        ("倍速步进 (←/→)", format!("{:.2}x", settings.speed_step)),
        (
            "OSD 像素字号 (←/→)",
            format!("{:.0} px", settings.osd_font_size),
        ),
        (
            "OSD 气泡位置",
            settings.osd_position.display_name().to_string(),
        ),
        (
            "快进显示底部进度条",
            if settings.osd_bar { "开启" } else { "关闭" }.to_string(),
        ),
        (
            "气泡显示百分比",
            if settings.osd_seek_percent {
                "开启"
            } else {
                "关闭"
            }
            .to_string(),
        ),
        ("保存配置到 config.toml", "按 Enter 写入".to_string()),
    ];

    let rows: Vec<Row> = items
        .iter()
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

    let table = Table::new(rows, [Constraint::Length(28), Constraint::Min(18)])
        .block(rounded_block("config.toml 设置"))
        .row_highlight_style(
            Style::default()
                .bg(C_SEL_BG)
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        );

    let mut state = TableState::default();
    state.select(Some(selected.min(items.len() - 1)));
    f.render_stateful_widget(table, chunks[1], &mut state);

    let notice = if let Some(w) = settings.config_warnings.first() {
        Line::from(Span::styled(
            format!("! {w}"),
            Style::default().fg(C_YELLOW),
        ))
    } else if saved_notice {
        Line::from(Span::styled(
            "已保存至 config.toml（键位自定义可直接编辑 [keys] 段）",
            Style::default().fg(C_GREEN),
        ))
    } else {
        Line::from("")
    };
    let help = Line::from(Span::styled(
        "[↑/↓] 选择   [Enter/Space/←/→] 切换与保存   [Esc] 返回主菜单",
        Style::default().fg(C_MUTED),
    ));
    f.render_widget(Paragraph::new(vec![notice, help]), chunks[2]);
}
