// vtplay 应用程序主入口
mod app;
mod audio;
mod config;
mod core;
mod error;
mod logger;
mod render;
mod tui;

use app::App;
use clap::Parser;
use config::Config;
use std::path::PathBuf;
use std::process;
use tui::{scan_dir_videos, AppSettings, Launcher, PlaylistEntry};

fn main() {
    let config = Config::parse();

    // 检查是否开启调试日志
    if config.debug || config.log_file.is_some() {
        let log_path = config
            .log_file
            .clone()
            .unwrap_or_else(|| PathBuf::from("vtplay.log"));
        let _ = logger::init_logger(log_path);
        log::info!("vtplay 启动，文件: {:?}", config.file);
    }

    if let Some(file) = &config.file {
        // 命令行显式指定文件/目录/URL：按设置决定是否扫描目录或同目录兄弟视频
        let settings = AppSettings::load();
        let mut launch_cfg = config.clone();
        launch_cfg.cli_hwdec_override = launch_cfg.has_cli_hwdec_override();
        if !launch_cfg.cli_hwdec_override {
            launch_cfg.hwdec = Some(settings.hwdec);
        }
        let (queue, start_idx) = build_cli_playlist(file, launch_cfg.start, settings.auto_scan_dir);
        play_queue(launch_cfg, queue, start_idx);
    } else {
        // 未指定参数：进入交互式 TUI 启动器菜单
        let mut launcher = Launcher::new();
        loop {
            match launcher.run() {
                Ok(Some(target)) => {
                    let settings = AppSettings::load();
                    let mut launch_cfg = config.clone();
                    launch_cfg.cli_hwdec_override = launch_cfg.has_cli_hwdec_override();
                    if !launch_cfg.cli_hwdec_override {
                        launch_cfg.hwdec = Some(settings.hwdec);
                    }
                    play_queue(launch_cfg, target.queue, target.start_idx);
                }
                Ok(None) => {
                    // 用户选择退出
                    break;
                }
                Err(err) => {
                    eprintln!("\x1b[31;1m[vtplay 启动器错误]\x1b[0m {err}");
                    process::exit(1);
                }
            }
        }
    }
}

fn build_cli_playlist(
    file: &PathBuf,
    start_pts: Option<f64>,
    auto_scan_dir: bool,
) -> (Vec<PlaylistEntry>, usize) {
    let url_or_path = file.to_string_lossy().to_string();
    let is_network = url_or_path.starts_with("http://")
        || url_or_path.starts_with("https://")
        || url_or_path.starts_with("rtsp://")
        || url_or_path.starts_with("rtmp://");

    if !is_network && file.is_dir() {
        let videos = scan_dir_videos(file);
        if !videos.is_empty() {
            let queue = videos
                .into_iter()
                .map(|p| PlaylistEntry::from_path_or_url(p.to_string_lossy().to_string(), None))
                .collect();
            return (queue, 0);
        }
    }

    if !is_network && auto_scan_dir {
        if let Some(parent) = file.parent() {
            let siblings = scan_dir_videos(parent);
            if !siblings.is_empty() {
                let canon = file.canonicalize().ok();
                let start_idx = siblings
                    .iter()
                    .position(|p| {
                        p == file || (canon.is_some() && p.canonicalize().ok() == canon)
                    })
                    .unwrap_or(0);
                let queue: Vec<PlaylistEntry> = siblings
                    .into_iter()
                    .enumerate()
                    .map(|(i, p)| {
                        let pts = if i == start_idx { start_pts } else { None };
                        PlaylistEntry::from_path_or_url(p.to_string_lossy().to_string(), pts)
                    })
                    .collect();
                return (queue, start_idx);
            }
        }
    }

    (
        vec![PlaylistEntry::from_path_or_url(url_or_path, start_pts)],
        0,
    )
}

fn play_queue(config: Config, queue: Vec<PlaylistEntry>, start_idx: usize) {
    let mut app = App::with_playlist(config, queue, start_idx);
    if let Err(err) = app.run() {
        log::error!("播放器运行致命错误: {err}");
        eprintln!("\x1b[31;1m[vtplay 运行错误]\x1b[0m {err}");
        process::exit(1);
    }
}
