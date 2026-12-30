//! Everything Positron does, shared by the command line, the tray app and the
//! installer. Decisions live in plain functions that take data, so they can be
//! tested without a particular machine state. Win32 calls live in `win` and in
//! the small wrappers next to the code that needs them.

pub mod apps;
pub mod audio;
pub mod browser;
pub mod com;
pub mod compare;
pub mod compress;
pub mod detect;
pub mod dialog;
pub mod evidence;
pub mod group;
pub mod idle;
pub mod install;
pub mod memory;
pub mod pe;
pub mod process;
pub mod report;
pub mod scan;
pub mod settings;
pub mod shortcut;
pub mod switch;
pub mod tray;
pub mod watch;
pub mod weburl;
pub mod win;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
