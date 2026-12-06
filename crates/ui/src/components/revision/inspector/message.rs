//! Word-wrapped commit subject and message body lines for [`super::CommitInspector`].

use std::rc::Rc;

use line_index::graphemes;
use loom::{
    Basis, Canvas, CanvasProps, Layout, Node as LoomNode, Scope, component, rsx, use_context,
};

use crate::components::context::Ui;
use crate::components::revision::format::text::{cell_width, extract_pr_and_subject};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct MessageLine {
    text: String,
    is_subject: bool,
}

impl MessageLine {
    pub(super) fn wrap(subject: &str, body: &str, width: u16) -> Vec<Self> {
        let max_cells = width.saturating_sub(2).max(1);
        let (_, clean_subject) = extract_pr_and_subject(subject);
        let display_subject = if clean_subject.is_empty() {
            subject
        } else {
            clean_subject
        };

        let mut lines: Vec<Self> = wrap_line(display_subject.trim(), max_cells)
            .into_iter()
            .map(|text| Self {
                text,
                is_subject: true,
            })
            .collect();

        let trimmed_body = body.trim_end();
        if !trimmed_body.is_empty() {
            lines.push(Self {
                text: String::new(),
                is_subject: false,
            });
            for raw_line in trimmed_body.lines() {
                for wrapped in wrap_line(raw_line, max_cells) {
                    lines.push(Self {
                        text: wrapped,
                        is_subject: false,
                    });
                }
            }
        }
        lines
    }
}

#[component]
pub(super) fn MessageEntry(scope: &mut Scope, line: MessageLine) -> LoomNode {
    let theme = *use_context::<Ui>(scope).theme;
    let base = theme.normal;
    let line = line.clone();

    rsx! {
        Canvas {
            layout: Layout {
                basis: Basis::Length(1),
                shrink: 0,
                fill: Some(base),
                ..Default::default()
            },
            ..,
            paint: Rc::new(move |paint: &mut loom::Paint<'_>| {
                if line.text.is_empty() {
                    return;
                }
                let area = paint.area();
                let style = if line.is_subject {
                    base
                } else {
                    base.fg(theme.tree.previous)
                };
                paint.write(area.x.saturating_add(1), area.y, &line.text, style);
            }),
        }
    }
}

fn wrap_line(raw_line: &str, max_cells: u16) -> Vec<String> {
    let max_cells = max_cells.max(1);
    let trimmed = raw_line.trim_end();
    if trimmed.is_empty() {
        return vec![String::new()];
    }

    let leading = trimmed.len() - trimmed.trim_start_matches(' ').len();
    let after = &trimmed[leading..];
    let cont_spaces = leading + list_marker_len(after);
    let cont_indent = if (cont_spaces as u16) < max_cells {
        " ".repeat(cont_spaces)
    } else {
        String::new()
    };
    let cont_w = cell_width(&cont_indent);

    let mut current = if (leading as u16) < max_cells {
        " ".repeat(leading)
    } else {
        String::new()
    };
    let mut current_w = cell_width(&current);
    let mut lines = Vec::new();
    let mut has_token = false;

    let flush = |lines: &mut Vec<String>, cur: &mut String, cur_w: &mut u16, has: &mut bool| {
        lines.push(std::mem::replace(cur, cont_indent.clone()));
        *cur_w = cont_w;
        *has = false;
    };

    for token in after.split_whitespace() {
        let token_w = cell_width(token);
        if current_w + u16::from(has_token) + token_w <= max_cells {
            if has_token {
                current.push(' ');
                current_w += 1;
            }
            current.push_str(token);
            current_w += token_w;
            has_token = true;
            continue;
        }
        if has_token {
            flush(&mut lines, &mut current, &mut current_w, &mut has_token);
        }
        if current_w + token_w <= max_cells {
            current.push_str(token);
            current_w += token_w;
            has_token = true;
        } else {
            for chunk in split_long_token(token, max_cells.saturating_sub(cont_w).max(1)) {
                let w = cell_width(&chunk);
                if has_token && current_w + w > max_cells {
                    flush(&mut lines, &mut current, &mut current_w, &mut has_token);
                }
                current.push_str(&chunk);
                current_w += w;
                has_token = true;
            }
        }
    }

    if !current.is_empty() || lines.is_empty() {
        lines.push(current);
    }
    lines
}

fn list_marker_len(after: &str) -> usize {
    for marker in ["- ", "* ", "+ "] {
        if after.starts_with(marker) {
            return marker.len();
        }
    }
    let digits = after.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0 && (after[digits..].starts_with(". ") || after[digits..].starts_with(") ")) {
        return digits + 2;
    }
    0
}

fn split_long_token(token: &str, max_cells: u16) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut used = 0u16;
    for g in graphemes(token, 1) {
        let w = g.width as u16;
        if !current.is_empty() && used + w > max_cells {
            chunks.push(std::mem::take(&mut current));
            used = 0;
        }
        current.push_str(g.text);
        used += w;
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}
