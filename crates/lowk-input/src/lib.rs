//! Lowk input: `BindSpec` -> backends, `BindEvent{action, phase}`, cursor
//! source, conflict detection, record mode.
//!
//! * [`combo`]: adapter trait the app shell implements over
//!   `tauri-plugin-global-shortcut` (no permission).
//! * [`lowlevel`] + `platform`: own CGEventTap / WH_KEYBOARD_LL + WH_MOUSE_LL
//!   hooks on dedicated threads (hold binds, modifier-only, mouse side buttons,
//!   swallowing). Hooks never log key content.
//! * [`manager::InputManager`]: routes binds, merges events, builds `BindReport`.
pub mod combo;
pub mod conflicts;
pub mod cursor;
mod engine;
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
mod health;
pub mod keys;
pub mod lowlevel;
pub mod manager;
pub mod matcher;
pub mod platform;

pub use combo::{ComboBackend, ComboEvents, ComboRegistrar};
pub use conflicts::{analyze as analyze_conflicts, soft_warning, Conflict, ConflictKind};
pub use cursor::SystemCursor;
pub use lowlevel::LowLevelBackend;
pub use manager::{InputManager, InputStatus};
pub use platform::{HookError, PermSnapshot};
