//! Behavioral tests for [`TerminalProbe`] environment fallbacks and [`Theme::resolve`].

use ui::{Rgb, TerminalProbe, Theme};

fn environment(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> + use<> {
    let pairs: Vec<(String, String)> = pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    move |key| {
        pairs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.to_owned())
    }
}

#[test]
fn supports_branch_drawing_falls_back_to_environment_only_when_unprobed() {
    let unprobed = TerminalProbe::default();
    assert!(!unprobed.supports_branch_drawing(environment(&[])));
    assert!(unprobed.supports_branch_drawing(environment(&[("TERM", "xterm-kitty")])));
    assert!(unprobed.supports_branch_drawing(environment(&[("TERM", "xterm-ghostty")])));
    assert!(unprobed.supports_branch_drawing(environment(&[("TERM", "wezterm")])));
    assert!(unprobed.supports_branch_drawing(environment(&[("TERM", "contour")])));
    assert!(unprobed.supports_branch_drawing(environment(&[("TERM_PROGRAM", "vscode")])));
    assert!(unprobed.supports_branch_drawing(environment(&[("TERM_PROGRAM", "WezTerm")])));
    assert!(unprobed.supports_branch_drawing(environment(&[("TERM_PROGRAM", "contour")])));
    assert!(!unprobed.supports_branch_drawing(environment(&[("TERM_PROGRAM", "Alacritty")])));

    let explicit_unsupported = TerminalProbe {
        branch_drawing: Some(false),
        ..Default::default()
    };
    assert!(!explicit_unsupported.supports_branch_drawing(environment(&[
        ("TERM", "xterm-kitty"),
        ("TERM_PROGRAM", "WezTerm"),
    ])));

    let explicit_supported = TerminalProbe {
        branch_drawing: Some(true),
        ..Default::default()
    };
    assert!(explicit_supported.supports_branch_drawing(environment(&[("TERM", "dumb")])));
}

#[test]
fn theme_resolve_combines_probed_background_and_truecolor_with_env_fallbacks() {
    let dark_truecolor = TerminalProbe {
        background: Some(Rgb(0x1e, 0x1e, 0x2e)),
        truecolor: Some(true),
        branch_drawing: None,
    };
    assert_eq!(
        Theme::resolve(dark_truecolor, environment(&[])).name,
        Theme::DARK.name
    );

    let light_truecolor = TerminalProbe {
        background: Some(Rgb(0xef, 0xf1, 0xf5)),
        truecolor: Some(true),
        branch_drawing: None,
    };
    assert_eq!(
        Theme::resolve(light_truecolor, environment(&[])).name,
        Theme::LIGHT.name
    );

    // `NO_COLOR` forces basic 16-colour palette even when XTGETTCAP reported truecolor.
    assert_ne!(
        Theme::resolve(dark_truecolor, environment(&[("NO_COLOR", "1")])).name,
        Theme::DARK.name
    );
}
