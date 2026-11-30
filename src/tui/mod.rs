// TUI 终端交互与界面子模块
pub mod event;
pub mod guard;
pub mod history;
pub mod launcher;
pub mod osd;
pub mod pixel_osd;
pub mod playlist;
pub mod settings;
pub mod text_width;

pub use event::{drain_actions, PlayerAction};
pub use guard::TerminalGuard;
#[allow(unused_imports)]
pub use history::{HistoryItem, HistoryManager};
#[allow(unused_imports)]
pub use launcher::{LaunchTarget, Launcher};
pub use osd::OsdState;
pub use playlist::{PlaylistEntry, PlaylistState, PlaylistTab};
pub use settings::{scan_dir_videos, AppSettings, FavoritesManager, LoopMode};
