//! Runtime key bindings decoded from the persistent string format.

use crokey::KeyCombination;

macro_rules! define_actions {
    ($($variant:ident => $field:ident),+ $(,)?) => {
        /// An action that can be assigned one or more keys.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Action {
            $($variant,)+
        }

        /// Parsed key combinations used by the component listeners.
        #[derive(Debug, Clone)]
        pub struct KeyMap {
            $($field: Vec<KeyCombination>,)+
        }

        impl KeyMap {
            /// Parses all configured key strings before the application takes over the
            /// terminal.
            pub fn from_config(config: &config::Keybindings) -> Result<Self, String> {
                Ok(Self {
                    $($field: parse(Action::$variant, &config.$field)?,)+
                })
            }

            pub fn matches(&self, action: Action, key: KeyCombination) -> bool {
                let keys = match action {
                    $(Action::$variant => &self.$field,)+
                };
                keys.contains(&key)
            }
        }
    };
}

define_actions! {
    Quit => quit,
    SwitchFocus => switch_focus,
    ToggleViewerMode => toggle_viewer_mode,
    ToggleWrap => toggle_wrap,
    PickLeft => pick_left,
    PickRight => pick_right,
    MoveDown => move_down,
    MoveUp => move_up,
    HalfPageDown => half_page_down,
    HalfPageUp => half_page_up,
    PageDown => page_down,
    PageUp => page_up,
    GotoTop => goto_top,
    GotoBottom => goto_bottom,
    MoveLeft => move_left,
    MoveRight => move_right,
    Open => open,
    Stage => stage,
    ToggleExplorerMode => toggle_explorer_mode,
    Search => search,
    ToggleScope => toggle_scope,
    JumpParent => jump_parent,
    JumpBack => jump_back,
    ToggleRefs => toggle_refs,
    ToggleSpotlight => toggle_spotlight,
}

/// A vertical navigation step resolved from a key press and viewport height.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerticalStep {
    Lines(i32),
    Top,
    Bottom,
}

impl KeyMap {
    pub fn vertical_step(&self, key: KeyCombination, viewport_lines: u16) -> Option<VerticalStep> {
        let page = i32::from(viewport_lines.max(1));
        let half = (page / 2).max(1);
        if self.matches(Action::MoveDown, key) {
            Some(VerticalStep::Lines(1))
        } else if self.matches(Action::MoveUp, key) {
            Some(VerticalStep::Lines(-1))
        } else if self.matches(Action::HalfPageDown, key) {
            Some(VerticalStep::Lines(half))
        } else if self.matches(Action::HalfPageUp, key) {
            Some(VerticalStep::Lines(-half))
        } else if self.matches(Action::PageDown, key) {
            Some(VerticalStep::Lines(page))
        } else if self.matches(Action::PageUp, key) {
            Some(VerticalStep::Lines(-page))
        } else if self.matches(Action::GotoTop, key) {
            Some(VerticalStep::Top)
        } else if self.matches(Action::GotoBottom, key) {
            Some(VerticalStep::Bottom)
        } else {
            None
        }
    }

    pub fn scroll_vertical(&self, key: KeyCombination, scroll: &loom::ScrollHandle) -> bool {
        let viewport_lines = scroll
            .metrics()
            .viewport_height
            .max(1)
            .min(u32::from(u16::MAX)) as u16;
        let Some(step) = self.vertical_step(key, viewport_lines) else {
            return false;
        };
        match step {
            VerticalStep::Lines(lines) => scroll.scroll_y_by(lines),
            VerticalStep::Top => scroll.scroll_y_to_start(),
            VerticalStep::Bottom => scroll.scroll_y_to_end(),
        }
        true
    }
}

impl Default for KeyMap {
    fn default() -> Self {
        Self::from_config(&config::Keybindings::default()).expect("built-in keys are valid")
    }
}

fn parse_key(value: &str) -> Result<KeyCombination, crokey::ParseKeyError> {
    if let [ch] = value.as_bytes()
        && ch.is_ascii_uppercase()
    {
        return Ok(KeyCombination::one_key(
            loom::crossterm::event::KeyCode::Char(char::from(*ch)),
            loom::crossterm::event::KeyModifiers::SHIFT,
        ));
    }
    crokey::parse(value).map(KeyCombination::normalized)
}

fn parse(action: Action, values: &[String]) -> Result<Vec<KeyCombination>, String> {
    values
        .iter()
        .map(|value| parse_key(value).map_err(|error| format!("{action:?}: {error}")))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use loom::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    #[test]
    fn defaults_parse_to_the_current_aliases() {
        let keys = KeyMap::default();
        assert!(keys.matches(Action::Quit, crokey::key!(q)));
        assert!(keys.matches(Action::SwitchFocus, crokey::key!(tab)));
        assert!(keys.matches(Action::MoveDown, crokey::key!(j)));
        assert!(keys.matches(Action::MoveDown, crokey::key!(down)));
        assert!(keys.matches(Action::ToggleViewerMode, crokey::key!(t)));
        assert!(keys.matches(Action::ToggleRefs, crokey::key!(t)));
        assert!(keys.matches(Action::ToggleSpotlight, crokey::key!(space)));
        assert!(keys.matches(Action::GotoTop, crokey::key!(g)));
        assert!(keys.matches(Action::GotoTop, crokey::key!(home)));
        assert!(keys.matches(Action::GotoBottom, crokey::key!(end)));
    }

    #[test]
    fn shift_g_matches_goto_bottom_in_both_crossterm_and_crokey_key_macro() {
        let keys = KeyMap::default();
        let crossterm_shift_g =
            KeyCombination::from(KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT))
                .normalized();
        assert!(keys.matches(Action::GotoBottom, crossterm_shift_g));
        assert!(keys.matches(Action::GotoBottom, crokey::key!(shift - g)));
    }

    #[test]
    fn vertical_step_computes_lines_half_page_page_and_ends() {
        let keys = KeyMap::default();
        assert_eq!(
            keys.vertical_step(crokey::key!(j), 20),
            Some(VerticalStep::Lines(1))
        );
        assert_eq!(
            keys.vertical_step(crokey::key!(k), 20),
            Some(VerticalStep::Lines(-1))
        );
        assert_eq!(
            keys.vertical_step(crokey::key!(ctrl - d), 20),
            Some(VerticalStep::Lines(10))
        );
        assert_eq!(
            keys.vertical_step(crokey::key!(ctrl - u), 20),
            Some(VerticalStep::Lines(-10))
        );
        assert_eq!(
            keys.vertical_step(crokey::key!(pagedown), 20),
            Some(VerticalStep::Lines(20))
        );
        assert_eq!(
            keys.vertical_step(crokey::key!(pageup), 20),
            Some(VerticalStep::Lines(-20))
        );
        assert_eq!(
            keys.vertical_step(crokey::key!(g), 20),
            Some(VerticalStep::Top)
        );
        assert_eq!(
            keys.vertical_step(crokey::key!(shift - g), 20),
            Some(VerticalStep::Bottom)
        );
        assert_eq!(keys.vertical_step(crokey::key!(q), 20), None);
    }

    #[test]
    fn invalid_configured_keys_are_reported() {
        let config = config::Keybindings {
            quit: vec!["not-a-real-key".to_owned()],
            ..Default::default()
        };
        assert!(KeyMap::from_config(&config).is_err());
    }
}
