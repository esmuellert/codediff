#![doc = include_str!("../README.md")]

//! Persistent user preferences for the `codediff` application.
//!
//! This crate owns the on-disk format and does not depend on the terminal, Git,
//! or any rendering implementation. Consumers convert these values into their
//! own runtime types at the composition root.

mod path;
mod store;

pub use path::{default_path, resolve};
pub use store::{ConfigStore, Error, Result};

use serde::{Deserialize, Serialize};

/// The current on-disk schema version.
pub const CURRENT_VERSION: u32 = 1;

/// The complete user preference file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    /// Used for future migrations.
    #[serde(default = "current_version")]
    pub version: u32,
    #[serde(default)]
    pub ui: UiConfig,
    #[serde(default)]
    pub diff: DiffConfig,
    #[serde(default)]
    pub keybindings: Keybindings,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: CURRENT_VERSION,
            ui: UiConfig::default(),
            diff: DiffConfig::default(),
            keybindings: Keybindings::default(),
        }
    }
}

impl Config {
    /// Rejects values that cannot produce a useful application layout.
    pub fn validate(&self) -> std::result::Result<(), String> {
        if self.version != CURRENT_VERSION {
            return Err(format!(
                "unsupported configuration version {}",
                self.version
            ));
        }
        if self.ui.explorer_width < 8 {
            return Err("ui.explorer_width must be at least 8".to_owned());
        }
        if self.ui.inspector_width < 8 {
            return Err("ui.inspector_width must be at least 8".to_owned());
        }
        self.keybindings.validate()
    }
}

fn current_version() -> u32 {
    CURRENT_VERSION
}

/// How two existing file versions are displayed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ViewerMode {
    #[default]
    SideBySide,
    Inline,
}

/// Which file-list projection opens by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ExplorerMode {
    #[default]
    Tree,
    List,
}

/// Which glyph set commit graphs use (`auto`, `advanced`, or `native`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum GraphStyle {
    #[default]
    Auto,
    Advanced,
    Native,
}

/// Preferences that affect the visible application layout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiConfig {
    #[serde(default)]
    pub viewer_mode: ViewerMode,
    /// Whether long source lines are split into terminal lines.
    #[serde(default = "default_wrap")]
    pub wrap: bool,
    /// A built-in theme name, or `auto` for terminal detection.
    #[serde(default = "default_theme")]
    pub theme: String,
    /// Width requested for the explorer pane before its border frame.
    #[serde(default = "default_explorer_width")]
    pub explorer_width: u16,
    /// Width requested for the commit inspector pane before its border frame.
    #[serde(default = "default_inspector_width")]
    pub inspector_width: u16,
    #[serde(default)]
    pub explorer_mode: ExplorerMode,
    /// Which glyph set commit graphs use (`auto`, `advanced`, or `native`).
    #[serde(default)]
    pub graph_style: GraphStyle,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            viewer_mode: ViewerMode::default(),
            wrap: default_wrap(),
            theme: default_theme(),
            explorer_width: default_explorer_width(),
            inspector_width: default_inspector_width(),
            explorer_mode: ExplorerMode::default(),
            graph_style: GraphStyle::default(),
        }
    }
}

fn default_wrap() -> bool {
    true
}

fn default_theme() -> String {
    "auto".to_owned()
}

fn default_explorer_width() -> u16 {
    40
}

fn default_inspector_width() -> u16 {
    40
}

/// Diff behaviour that changes what counts as a visible change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct DiffConfig {
    #[serde(default)]
    pub ignore_trim_whitespace: bool,
}

macro_rules! define_keybindings {
    ($($name:ident => [$($default:literal),+ $(,)?]),+ $(,)?) => {
        /// User-editable key aliases. The UI parses these strings into terminal keys.
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(default)]
        pub struct Keybindings {
            $(pub $name: Vec<String>,)+
        }

        impl Default for Keybindings {
            fn default() -> Self {
                Self {
                    $($name: [$($default.to_owned()),+].into_iter().collect(),)+
                }
            }
        }

        impl Keybindings {
            fn validate(&self) -> std::result::Result<(), String> {
                let bindings = [$((stringify!($name), &self.$name),)+];
                for (name, values) in bindings {
                    if values.is_empty() {
                        return Err(format!("keybindings.{name} must not be empty"));
                    }
                    if values.iter().any(|value| value.trim().is_empty()) {
                        return Err(format!("keybindings.{name} contains an empty key"));
                    }
                }
                Ok(())
            }
        }
    };
}

define_keybindings! {
    quit => ["q"],
    switch_focus => ["tab"],
    toggle_viewer_mode => ["t"],
    toggle_wrap => ["w"],
    pick_left => ["a"],
    pick_right => ["b"],
    move_down => ["j", "down"],
    move_up => ["k", "up"],
    half_page_down => ["ctrl-d"],
    half_page_up => ["ctrl-u"],
    page_down => ["pagedown"],
    page_up => ["pageup"],
    goto_top => ["g", "home"],
    goto_bottom => ["G", "end"],
    move_left => ["h", "left"],
    move_right => ["l", "right"],
    open => ["enter"],
    stage => ["space"],
    toggle_explorer_mode => ["i"],
    search => ["/"],
    toggle_scope => ["r"],
    jump_parent => ["p"],
    jump_back => ["backspace"],
    toggle_refs => ["t"],
    toggle_spotlight => ["space"],
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_current_application() {
        let config = Config::default();
        assert_eq!(config.version, CURRENT_VERSION);
        assert_eq!(config.ui.viewer_mode, ViewerMode::SideBySide);
        assert!(config.ui.wrap);
        assert_eq!(config.ui.theme, "auto");
        assert_eq!(config.ui.explorer_width, 40);
        assert_eq!(config.ui.inspector_width, 40);
        assert_eq!(config.ui.explorer_mode, ExplorerMode::Tree);
        assert!(!config.diff.ignore_trim_whitespace);
        assert_eq!(config.keybindings.quit, ["q"]);
        assert!(config.validate().is_ok());
    }

    #[test]
    fn partial_json_keeps_defaults_for_missing_sections() {
        let config: Config =
            serde_json::from_str(r#"{"ui":{"viewer_mode":"inline"},"keybindings":{"quit":["x"]}}"#)
                .unwrap();
        assert_eq!(config.ui.viewer_mode, ViewerMode::Inline);
        assert_eq!(config.ui.explorer_width, 40);
        assert_eq!(config.ui.inspector_width, 40);
        assert_eq!(config.keybindings.quit, ["x"]);
        assert_eq!(config.keybindings.move_down, ["j", "down"]);
        assert!(config.validate().is_ok());
    }

    #[test]
    fn invalid_dimensions_are_rejected() {
        let mut config = Config::default();
        config.ui.explorer_width = 7;
        assert!(config.validate().is_err());

        let mut config = Config::default();
        config.ui.inspector_width = 7;
        assert!(config.validate().is_err());
    }

    #[test]
    fn legacy_removed_keybindings_deserialize_cleanly() {
        let config: Config = serde_json::from_str(
            r#"{
                "keybindings": {
                    "quit": ["q"],
                    "start": ["0"],
                    "end": ["$"],
                    "focus_next": ["right"],
                    "focus_previous": ["left"],
                    "swap_revisions": ["s"]
                }
            }"#,
        )
        .unwrap();
        assert_eq!(config.keybindings.quit, ["q"]);
        assert_eq!(config.keybindings.switch_focus, ["tab"]);
        assert_eq!(config.keybindings.goto_top, ["g", "home"]);
        assert_eq!(config.keybindings.goto_bottom, ["G", "end"]);
        assert!(config.validate().is_ok());
    }

    #[test]
    fn ui_graph_style_mode_parses_all_variants_and_defaults_to_auto() {
        let omitted: Config = serde_json::from_str("{}").unwrap();
        assert_eq!(omitted.ui.graph_style, GraphStyle::Auto);

        for (raw, expected) in [
            ("auto", GraphStyle::Auto),
            ("advanced", GraphStyle::Advanced),
            ("native", GraphStyle::Native),
        ] {
            let parsed: Config =
                serde_json::from_str(&format!(r#"{{"ui": {{"graph_style": "{raw}"}}}}"#)).unwrap();
            assert_eq!(parsed.ui.graph_style, expected);
        }
    }
}
