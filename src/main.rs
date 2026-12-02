// vtplay 应用程序主入口
mod app;
mod audio;
mod config;
mod core;
mod error;
mod i18n;
mod logger;
mod render;
mod subtitle;
mod tui;

use app::App;
use clap::{CommandFactory, FromArgMatches};
use config::Config;
use i18n::Lang;
use std::path::PathBuf;
use std::process;
use tui::{AppSettings, Launcher, PlaylistEntry, scan_dir_videos};

fn main() {
    let mut cmd = Config::command();
    let cli_i18n = i18n::I18n(Lang::from_env());
    cmd = cmd.about(cli_i18n.tr("app.cli_about"));
    let matches = cmd.get_matches();
    let config = Config::from_arg_matches(&matches).unwrap_or_else(|e| e.exit());

    if config.dump_config {
        print!("{}", AppSettings::dump_default_toml());
        return;
    }

    // 检查是否开启调试日志
    if config.debug || config.log_file.is_some() {
        let log_path = config
            .log_file
            .clone()
            .unwrap_or_else(|| PathBuf::from("vtplay.log"));
        let _ = logger::init_logger(log_path);
        log::info!("vtplay 启动，目标: {:?}", config.files);
    }

    if !config.files.is_empty() {
        for file in &config.files {
            if is_audio_only_file(file) {
                let msg = cli_i18n.tr_fmt(
                    "app.audio_only_err",
                    &[("path", &file.display().to_string())],
                );
                eprintln!("\x1b[31;1m[vtplay]\x1b[0m {msg}");
                process::exit(1);
            }
        }
        // 命令行显式指定文件/目录/URL：默认只播指定目标，播完即退出；仅在传 --scan-dir 时扫描同目录
        let settings = AppSettings::load();
        let mut launch_cfg = config.clone();
        launch_cfg.cli_exit_on_finish = true;
        launch_cfg.cli_hwdec_override = launch_cfg.has_cli_hwdec_override();
        if !launch_cfg.cli_hwdec_override {
            launch_cfg.hwdec = Some(settings.hwdec);
        }
        let (queue, start_idx) = build_cli_playlist(&config.files, launch_cfg.start, launch_cfg.scan_dir);
        if queue.is_empty() {
            let first = config.files[0].display().to_string();
            eprintln!("\x1b[31;1m[vtplay]\x1b[0m 未找到可播放视频: {first}");
            process::exit(1);
        }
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
                    if let Err(err) = try_play_queue(launch_cfg, target.queue, target.start_idx) {
                        log::warn!("启动器播放失败，已退回主菜单: {err}");
                        let msg = i18n::I18n(settings.language.resolve())
                            .tr_fmt("app.play_failed", &[("err", &err.to_string())]);
                        launcher.set_status_message(msg);
                    }
                }
                Ok(None) => {
                    // 用户选择退出
                    break;
                }
                Err(err) => {
                    eprintln!(
                        "\x1b[31;1m{}\x1b[0m {err}",
                        cli_i18n.tr("app.launcher_err_prefix")
                    );
                    process::exit(1);
                }
            }
        }
    }
}

fn build_cli_playlist(
    files: &[PathBuf],
    start_pts: Option<f64>,
    scan_dir: bool,
) -> (Vec<PlaylistEntry>, usize) {
    let is_net = |s: &str| {
        s.starts_with("http://")
            || s.starts_with("https://")
            || s.starts_with("rtsp://")
            || s.starts_with("rtmp://")
    };

    if files.len() == 1 {
        let file = &files[0];
        let url_or_path = file.to_string_lossy().to_string();
        let network = is_net(&url_or_path);

        if !network && file.is_dir() {
            let videos = scan_dir_videos(file);
            let queue = videos
                .into_iter()
                .enumerate()
                .map(|(i, p)| {
                    let pts = if i == 0 { start_pts } else { None };
                    PlaylistEntry::from_path_or_url(p.to_string_lossy().to_string(), pts)
                })
                .collect();
            return (queue, 0);
        }

        if !network && scan_dir {
            if let Some(parent) = file.parent() {
                let siblings = scan_dir_videos(parent);
                if !siblings.is_empty() {
                    let canon = file.canonicalize().ok();
                    let start_idx = siblings
                        .iter()
                        .position(|p| p == file || (canon.is_some() && p.canonicalize().ok() == canon))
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

        return (
            vec![PlaylistEntry::from_path_or_url(url_or_path, start_pts)],
            0,
        );
    }

    let mut queue = Vec::new();
    for file in files {
        let url_or_path = file.to_string_lossy().to_string();
        if !is_net(&url_or_path) && file.is_dir() {
            for p in scan_dir_videos(file) {
                let pts = if queue.is_empty() { start_pts } else { None };
                queue.push(PlaylistEntry::from_path_or_url(
                    p.to_string_lossy().to_string(),
                    pts,
                ));
            }
        } else {
            let pts = if queue.is_empty() { start_pts } else { None };
            queue.push(PlaylistEntry::from_path_or_url(url_or_path, pts));
        }
    }
    (queue, 0)
}

fn is_audio_only_file(path: &std::path::Path) -> bool {
    const AUDIO_EXTS: &[&str] = &["mp3", "flac", "wav", "aac", "m4a", "ogg", "opus"];
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| AUDIO_EXTS.contains(&ext.to_ascii_lowercase().as_str()))
}

fn try_play_queue(
    config: Config,
    queue: Vec<PlaylistEntry>,
    start_idx: usize,
) -> error::Result<()> {
    let mut app = App::with_playlist(config, queue, start_idx);
    app.run()?;
    Ok(())
}

fn play_queue(config: Config, queue: Vec<PlaylistEntry>, start_idx: usize) {
    if let Err(err) = try_play_queue(config, queue, start_idx) {
        log::error!("播放器运行致命错误: {err}");
        let prefix = i18n::I18n(Lang::from_env()).tr("app.runtime_err_prefix");
        eprintln!("\x1b[31;1m{prefix}\x1b[0m {err}");
        process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_audio_only_file() {
        assert!(is_audio_only_file(std::path::Path::new("song.mp3")));
        assert!(is_audio_only_file(std::path::Path::new("track.FLAC")));
        assert!(!is_audio_only_file(std::path::Path::new("movie.mp4")));
        assert!(!is_audio_only_file(std::path::Path::new("clip.mkv")));
    }

    #[test]
    fn test_build_cli_playlist_applies_start_only_to_initial_entry() {
        let dir = std::env::temp_dir().join("vtplay_test_cli_start");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ep1 = dir.join("01.mp4");
        let ep2 = dir.join("02.mp4");
        std::fs::write(&ep1, b"").unwrap();
        std::fs::write(&ep2, b"").unwrap();

        let (queue, idx) = build_cli_playlist(&[ep1], Some(120.0), true);
        assert_eq!(queue.len(), 2);
        assert_eq!(idx, 0);
        assert_eq!(queue[0].start_pts, Some(120.0));

        // CLI 默认不扫同目录，仅播传入文件
        let (single_q, single_idx) = build_cli_playlist(&[ep2.clone()], Some(15.0), false);
        assert_eq!(single_q.len(), 1);
        assert_eq!(single_idx, 0);
        assert_eq!(single_q[0].start_pts, Some(15.0));
        assert_eq!(queue[1].start_pts, None);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
