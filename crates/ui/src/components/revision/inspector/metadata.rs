//! Variant 1 8-column key-value metadata fields for [`super::CommitInspector`].

use std::rc::Rc;

use loom::{
    Basis, Canvas, CanvasProps, Layout, Node as LoomNode, Scope, component, rsx, use_context,
};
use ratatui::layout::Rect;
use ratatui::style::Color;

use crate::Commit;
use crate::components::context::Ui;
use crate::components::revision::format::author::{author_color, clean_author};
use crate::components::revision::format::capsule::Capsule;
use crate::components::revision::format::date::format_local_datetime;
use crate::components::revision::format::text::truncate;

const KEY_GUTTER: u16 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RefField {
    Refs,
    Tags,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum MetadataField {
    Commit {
        hash: String,
        datetime: String,
    },
    Author {
        name: String,
        color: Color,
        email: Option<String>,
    },
    Parents(Vec<String>),
    Capsules {
        label: &'static str,
        pills: Vec<Capsule>,
        toggle: Option<RefField>,
    },
}

impl MetadataField {
    pub(super) fn from_commit(
        commit: &Commit,
        author_email: Option<&str>,
        width: u16,
        refs_expanded: bool,
        tags_expanded: bool,
        theme: &crate::theme::Theme,
    ) -> Vec<Self> {
        let mut fields = vec![
            Self::Commit {
                hash: commit.hash.as_str().to_owned(),
                datetime: format_local_datetime(commit.timestamp, &commit.date),
            },
            Self::Author {
                name: clean_author(&commit.author),
                color: author_color(&commit.author, theme),
                email: author_email.filter(|e| !e.is_empty()).map(str::to_owned),
            },
        ];

        if !commit.parents.is_empty() {
            fields.push(Self::Parents(
                commit
                    .parents
                    .iter()
                    .map(|p| p.as_str().to_owned())
                    .collect(),
            ));
        }

        let avail = width.saturating_sub(KEY_GUTTER + 1).max(3);
        let refs_all = Capsule::branches_and_pr(commit);
        push_capsule_fields(
            &mut fields,
            " refs   ",
            RefField::Refs,
            &refs_all,
            avail,
            refs_expanded,
        );
        let tags_all = Capsule::tags(commit);
        push_capsule_fields(
            &mut fields,
            " tags   ",
            RefField::Tags,
            &tags_all,
            avail,
            tags_expanded,
        );

        fields
    }
}

#[component]
pub(super) fn MetadataEntry(scope: &mut Scope, field: MetadataField) -> LoomNode {
    let theme = *use_context::<Ui>(scope).theme;
    let base = theme.normal;
    let field = field.clone();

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
                let area = paint.area();
                let key_style = base.fg(theme.tree.count);
                let value_budget = area.width.saturating_sub(KEY_GUTTER + 1);
                let y = area.y;

                match &field {
                    MetadataField::Commit { hash, datetime } => {
                        paint.write(area.x, y, " commit ", key_style);
                        let mut x = area.x.saturating_add(KEY_GUTTER);
                        let hash_str = truncate(hash, value_budget);
                        x = x.saturating_add(paint.write(
                            x,
                            y,
                            &hash_str,
                            base.fg(theme.change.modified),
                        ));
                        let used = x.saturating_sub(area.x.saturating_add(KEY_GUTTER));
                        let rem = value_budget.saturating_sub(used);
                        if rem > 3 {
                            x = x.saturating_add(paint.write(x, y, " · ", key_style));
                            let dt_fit = truncate(datetime, rem.saturating_sub(3));
                            paint.write(x, y, &dt_fit, base.fg(theme.code.parameter));
                        }
                    }
                    MetadataField::Author { name, color, email } => {
                        paint.write(area.x, y, " author ", key_style);
                        let name_fit = truncate(name, value_budget);
                        let mut ax = area.x.saturating_add(KEY_GUTTER);
                        ax = ax.saturating_add(paint.write(ax, y, &name_fit, base.fg(*color)));
                        if let Some(email) = email.as_deref() {
                            let used = ax.saturating_sub(area.x.saturating_add(KEY_GUTTER));
                            let rem = value_budget.saturating_sub(used);
                            if rem > 5 {
                                ax = ax.saturating_add(paint.write(ax, y, " ", key_style));
                                let email_fit =
                                    truncate(&format!("<{email}>"), rem.saturating_sub(1));
                                paint.write(ax, y, &email_fit, key_style);
                            }
                        }
                    }
                    MetadataField::Parents(parents) => {
                        paint.write(area.x, y, " parent ", key_style);
                        let parent_style = base.fg(theme.tree.name);
                        let mut px = area.x.saturating_add(KEY_GUTTER);
                        let mut rem = value_budget;
                        for (idx, parent) in parents.iter().enumerate() {
                            if idx > 0 {
                                if rem <= 3 {
                                    break;
                                }
                                px = px.saturating_add(paint.write(px, y, " · ", key_style));
                                rem = rem.saturating_sub(3);
                            }
                            if rem == 0 {
                                break;
                            }
                            let p = truncate(parent, rem);
                            let pw = paint.write(px, y, &p, parent_style);
                            px = px.saturating_add(pw);
                            rem = rem.saturating_sub(pw);
                        }
                    }
                    MetadataField::Capsules { label, pills, .. } => {
                        paint.write(area.x, y, label, key_style);
                        let mut cx = area.x.saturating_add(KEY_GUTTER);
                        for (idx, capsule) in pills.iter().enumerate() {
                            if idx > 0 {
                                cx = cx.saturating_add(1);
                            }
                            if cx >= area.right() {
                                break;
                            }
                            let cap_area = Rect::new(cx, y, area.right().saturating_sub(cx), 1);
                            let used = capsule.paint(paint, cap_area, &theme, base, false);
                            cx = cx.saturating_add(used);
                        }
                    }
                }
            }),
        }
    }
}

fn push_capsule_fields(
    out: &mut Vec<MetadataField>,
    label: &'static str,
    group: RefField,
    capsules: &[Capsule],
    avail: u16,
    expanded: bool,
) {
    if capsules.is_empty() {
        return;
    }
    let (collapsed, has_overflow) = Capsule::collapse_line(capsules, avail);
    let lines = if expanded {
        Capsule::wrap_lines(capsules, avail)
    } else {
        vec![collapsed]
    };
    let toggle = (has_overflow || expanded || lines.len() > 1).then_some(group);
    for (idx, pills) in lines.into_iter().enumerate() {
        out.push(MetadataField::Capsules {
            label: if idx == 0 { label } else { "        " },
            pills,
            toggle,
        });
    }
}
