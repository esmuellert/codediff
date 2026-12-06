//! Shared rounded pill primitive for headers and ref/PR capsules.

use std::rc::Rc;

use loom::{
    Basis, Bubble, Canvas, CanvasProps, Layout, Listeners, Node, Paint, Scope, component,
    crossterm::event::MouseButton, rsx, use_context,
};
use ratatui::style::{Color, Style};

use crate::components::context::Ui;
use crate::theme::{Rgb, blend};

const ACTIVE_PILL_ALPHA: u32 = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PillFill {
    Solid(Option<Color>),
    Tinted(Color, u32),
}

#[derive(Clone, PartialEq, Eq)]
pub struct PillSegment {
    pub text: Rc<str>,
    pub fg: Color,
}

impl PillSegment {
    pub fn new(text: impl Into<Rc<str>>, fg: Color) -> Self {
        Self {
            text: text.into(),
            fg,
        }
    }
}

fn cell_width(text: &str) -> u16 {
    line_index::LineIndex::new(text, 1).width().0 as u16
}

fn resolve_pill_rgb(fill: PillFill, background: Option<Color>) -> Option<(Rgb, Rgb)> {
    let Some(Color::Rgb(br, bg, bb)) = background else {
        return None;
    };
    let background_rgb = Rgb(br, bg, bb);
    let pill_rgb = match fill {
        PillFill::Solid(Some(Color::Rgb(r, g, b))) => Rgb(r, g, b),
        PillFill::Tinted(Color::Rgb(fr, fg, fb), alpha) => {
            blend(Rgb(fr, fg, fb), background_rgb, alpha)
        }
        _ => return None,
    };
    Some((pill_rgb, background_rgb))
}

#[component]
pub fn Pill(
    scope: &mut Scope,
    segments: Rc<[PillSegment]>,
    active: bool,
    on_click: Option<Rc<dyn Fn()>>,
) -> Node {
    let theme = *use_context::<Ui>(scope).theme;
    let width = Pill::width(segments.iter().map(|seg| seg.text.as_ref()));
    let background = theme.normal.bg;
    let accent = theme.border_focused.fg.unwrap_or(theme.tree.name);
    let active = *active;
    let fill = if active {
        PillFill::Tinted(accent, ACTIVE_PILL_ALPHA)
    } else {
        PillFill::Solid(theme.surface.bg)
    };
    let listeners = if let Some(on_click) = on_click.as_ref().map(Rc::clone) {
        Listeners::new().on_mouse_down(move |mouse| {
            if mouse.button == Some(MouseButton::Left) {
                on_click();
                Bubble::Stop
            } else {
                Bubble::Continue
            }
        })
    } else {
        Listeners::default()
    };
    let segments = Rc::clone(segments);

    rsx! {
        Canvas {
            listeners,
            layout: Layout {
                basis: Basis::Length(width),
                shrink: 0,
                fill: Some(theme.normal),
                ..Default::default()
            },
            paint: Rc::new(move |paint: &mut Paint<'_>| {
                let area = paint.area();
                if area.width == 0 || area.height == 0 {
                    return;
                }
                Pill::paint(
                    paint,
                    area.x,
                    area.y,
                    segments
                        .iter()
                        .map(|seg| (seg.text.as_ref(), if active { accent } else { seg.fg })),
                    fill,
                    background,
                );
            }),
            ..
        }
    }
}

impl Pill {
    pub fn width<'a>(segments: impl IntoIterator<Item = &'a str>) -> u16 {
        2u16.saturating_add(segments.into_iter().map(cell_width).sum::<u16>())
    }

    pub fn paint_box(
        paint: &mut Paint<'_>,
        x: u16,
        y: u16,
        width: u16,
        fill: PillFill,
        fallback: Style,
        background: Option<Color>,
    ) -> Style {
        let (cap_l, cap_r, cap_style, interior) =
            if let Some((pill_rgb, bg_rgb)) = resolve_pill_rgb(fill, background) {
                let pill_color = Color::from(pill_rgb);
                let bg_color = Color::from(bg_rgb);
                (
                    "\u{e0b6}",
                    "\u{e0b4}",
                    Style::new().fg(pill_color).bg(bg_color),
                    Style::new().bg(pill_color),
                )
            } else {
                ("[", "]", fallback, fallback.fg(Color::Reset))
            };
        paint.set(x, y, cap_l, cap_style);
        paint.set(x + width - 1, y, cap_r, cap_style);
        for col in (x + 1)..(x + width - 1) {
            paint.set(col, y, " ", interior);
        }
        interior
    }

    pub fn paint<'a>(
        paint: &mut Paint<'_>,
        x: u16,
        y: u16,
        segments: impl IntoIterator<Item = (&'a str, Color)>,
        fill: PillFill,
        background: Option<Color>,
    ) -> u16 {
        if let Some((pill_rgb, background_rgb)) = resolve_pill_rgb(fill, background) {
            let pill_color = Color::from(pill_rgb);
            let background_color = Color::from(background_rgb);
            let cap_style = Style::new().fg(pill_color).bg(background_color);
            paint.set(x, y, "\u{e0b6}", cap_style);
            let mut cur = x.saturating_add(1);
            for (text, fg) in segments {
                if !text.is_empty() {
                    cur = cur.saturating_add(paint.write(
                        cur,
                        y,
                        text,
                        Style::new().fg(fg).bg(pill_color),
                    ));
                }
            }
            paint.set(cur, y, "\u{e0b4}", cap_style);
            return cur.saturating_sub(x).saturating_add(1);
        }

        let mut first_fg = None;
        let mut cur = x.saturating_add(1);
        for (text, fg) in segments {
            first_fg.get_or_insert(fg);
            if !text.is_empty() {
                let seg_style = match background {
                    Some(bg) => Style::new().fg(fg).bg(bg),
                    None => Style::new().fg(fg),
                };
                cur = cur.saturating_add(paint.write(cur, y, text, seg_style));
            }
        }
        let bracket_fg = first_fg.unwrap_or(Color::Reset);
        let bracket_style = match background {
            Some(bg) => Style::new().fg(bracket_fg).bg(bg),
            None => Style::new().fg(bracket_fg),
        };
        paint.set(x, y, "[", bracket_style);
        paint.set(cur, y, "]", bracket_style);
        cur.saturating_sub(x).saturating_add(1)
    }
}
