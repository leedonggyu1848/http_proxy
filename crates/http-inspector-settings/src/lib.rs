//! Application settings rules that do not depend on the user interface:
//! storage locations, the proxy listener port, and the theme, language,
//! body store limit, and save directory preferences.

pub mod body_store;
pub mod language;
pub mod paths;
pub mod port;
pub mod save_directory;
pub mod theme;
