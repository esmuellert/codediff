//! The flex pass: hypothetical sizes, free space, growing, shrinking,
//! freezing, and the rectangles that come out.

use ratatui::layout::Rect;

use super::{Axis, Basis, Layout};

/// One child, as the flex pass sees it: what it asked for, and what it
/// measured when it asked for `Auto`.
pub(crate) struct Item {
    pub layout: Layout,
    /// What the measure pass found, on the main axis.
    pub measured: u16,
}

/// What the pass decided.
pub(crate) struct Assigned {
    /// One rectangle per child, in child order. Hidden children get
    /// `Rect::ZERO`.
    pub areas: Vec<Rect>,
    /// A child was left below its minimum, so the container cannot show its
    /// children at this size.
    pub too_small: bool,
}

/// Lays `children` out inside `inner`.
pub(crate) fn assign(axis: Axis, inner: Rect, gap: u16, children: &[Item]) -> Assigned {
    if axis == Axis::Over {
        return over(inner, children);
    }

    let main_room = if axis == Axis::Across {
        inner.width
    } else {
        inner.height
    };
    let cross_room = if axis == Axis::Across {
        inner.height
    } else {
        inner.width
    };

    let shown: Vec<usize> = (0..children.len())
        .filter(|&i| !children[i].layout.hidden)
        .collect();
    let gaps = gap.saturating_mul(shown.len().saturating_sub(1) as u16);
    let room = main_room.saturating_sub(gaps);

    let main = resolve(axis, room, children, &shown);

    // Stretch the cross axis within the child's bounds.
    let mut areas = vec![Rect::ZERO; children.len()];
    let mut at = if axis == Axis::Across {
        inner.x
    } else {
        inner.y
    };
    let mut left = main_room;
    let mut too_small = false;

    for &i in &shown {
        let layout = children[i].layout;
        // Clip each child to the remaining main-axis space.
        let size = main[i].min(left);
        let cross = clamp(
            cross_room,
            min_on(layout, cross_axis(axis)),
            max_on(layout, cross_axis(axis)),
        );

        areas[i] = if axis == Axis::Across {
            Rect {
                x: at,
                y: inner.y,
                width: size,
                height: cross,
            }
        } else {
            Rect {
                x: inner.x,
                y: at,
                width: cross,
                height: size,
            }
        };

        // Record children that fall below their minimums.
        if areas[i].width < layout.min_width || areas[i].height < layout.min_height {
            too_small = true;
        }

        at = at.saturating_add(size).saturating_add(gap);
        left = left.saturating_sub(size).saturating_sub(gap);
    }

    Assigned { areas, too_small }
}

/// Assigns the inner rectangle to every visible child.
fn over(inner: Rect, children: &[Item]) -> Assigned {
    let mut areas = vec![Rect::ZERO; children.len()];
    let mut too_small = false;
    for (i, child) in children.iter().enumerate() {
        if child.layout.hidden {
            continue;
        }
        areas[i] = inner;
        if inner.width < child.layout.min_width || inner.height < child.layout.min_height {
            too_small = true;
        }
    }
    Assigned { areas, too_small }
}

/// Resolves flexible sizes without wrapping.
fn resolve(axis: Axis, room: u16, children: &[Item], shown: &[usize]) -> Vec<u16> {
    let mut size = vec![0u16; children.len()];
    let mut frozen = vec![false; children.len()];

    // Clamp each child's hypothetical size to its bounds.
    for &i in shown {
        let layout = children[i].layout;
        let hypothetical_size = match layout.basis {
            Basis::Auto => children[i].measured,
            Basis::Length(n) => n,
            // What a percentage is a share of is the inner main size.
            Basis::Percent(n) => (u32::from(room) * u32::from(n) / 100) as u16,
        };
        size[i] = clamp(
            hypothetical_size,
            min_on(layout, axis),
            max_on(layout, axis),
        );
    }

    // Each round freezes a bounded child, so the loop terminates.
    for _ in 0..=shown.len() {
        let taken: u32 = shown.iter().map(|&i| u32::from(size[i])).sum();
        let free = i64::from(room) - i64::from(taken);

        if free == 0 {
            break;
        }

        let movable: Vec<usize> = shown
            .iter()
            .copied()
            .filter(|&i| {
                !frozen[i]
                    && if free > 0 {
                        children[i].layout.grow > 0
                    } else {
                        children[i].layout.shrink > 0
                    }
            })
            .collect();

        if movable.is_empty() {
            break;
        }

        let shares: Vec<u32> = movable
            .iter()
            .map(|&i| {
                if free > 0 {
                    // Grow in proportion to the grow factors.
                    u32::from(children[i].layout.grow)
                } else {
                    // Shrink in proportion to the scaled shrink factors.
                    u32::from(children[i].layout.shrink) * u32::from(size[i])
                }
            })
            .collect();

        let total: u32 = shares.iter().sum();
        if total == 0 {
            break;
        }

        let moving = free.unsigned_abs() as u32;
        let mut given = vec![0u32; movable.len()];
        let mut remainders = Vec::with_capacity(movable.len());
        let mut handed = 0u32;

        for (n, (&i, &share)) in movable.iter().zip(&shares).enumerate() {
            let exact = u64::from(moving) * u64::from(share);
            let whole = (exact / u64::from(total)) as u32;
            given[n] = whole;
            handed += whole;
            remainders.push((exact % u64::from(total), i, n));
            let _ = i;
        }

        // Give remainder cells to the largest fractional parts, in child order on ties.
        remainders.sort_by(|a, b| b.0.cmp(&a.0).then(a.2.cmp(&b.2)));
        let mut left = moving.saturating_sub(handed);
        for &(_, _, n) in &remainders {
            if left == 0 {
                break;
            }
            given[n] += 1;
            left -= 1;
        }

        let mut froze = false;
        for (n, &i) in movable.iter().enumerate() {
            let layout = children[i].layout;
            let unclamped_size = if free > 0 {
                u32::from(size[i]).saturating_add(given[n])
            } else {
                u32::from(size[i]).saturating_sub(given[n])
            };
            let unclamped_size = unclamped_size.min(u32::from(u16::MAX)) as u16;
            let clamped = clamp(unclamped_size, min_on(layout, axis), max_on(layout, axis));
            if clamped != unclamped_size {
                frozen[i] = true;
                froze = true;
            }
            size[i] = clamped;
        }

        // Nothing hit a bound, so the space is spent and the pass is done.
        if !froze {
            break;
        }
    }

    size
}

fn cross_axis(axis: Axis) -> Axis {
    match axis {
        Axis::Across => Axis::Down,
        Axis::Down => Axis::Across,
        Axis::Over => Axis::Over,
    }
}

fn min_on(layout: Layout, axis: Axis) -> u16 {
    match axis {
        Axis::Across => layout.min_width,
        Axis::Down => layout.min_height,
        Axis::Over => 0,
    }
}

fn max_on(layout: Layout, axis: Axis) -> Option<u16> {
    match axis {
        Axis::Across => layout.max_width,
        Axis::Down => layout.max_height,
        Axis::Over => None,
    }
}

fn clamp(n: u16, min: u16, max: Option<u16>) -> u16 {
    let n = n.max(min);
    match max {
        Some(m) => n.min(m.max(min)),
        None => n,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(layout: Layout, measured: u16) -> Item {
        Item { layout, measured }
    }

    #[test]
    fn assign_resolves_basis_gaps_and_too_small_minimums() {
        let gapped = assign(
            Axis::Across,
            Rect {
                x: 0,
                y: 0,
                width: 10,
                height: 4,
            },
            2,
            &[
                item(
                    Layout {
                        grow: 1,
                        basis: Basis::Length(0),
                        ..Default::default()
                    },
                    0,
                ),
                item(
                    Layout {
                        grow: 1,
                        basis: Basis::Length(0),
                        ..Default::default()
                    },
                    0,
                ),
            ],
        );
        assert_eq!(
            gapped.areas.iter().map(|r| r.width).collect::<Vec<_>>(),
            vec![4, 4]
        );
        assert!(!gapped.too_small);

        let cramped = assign(
            Axis::Across,
            Rect {
                x: 0,
                y: 0,
                width: 10,
                height: 4,
            },
            0,
            &[item(
                Layout {
                    min_width: 20,
                    ..Default::default()
                },
                0,
            )],
        );
        assert!(cramped.too_small);
    }

    #[test]
    fn stack_axis_gives_every_child_the_parent_rectangle() {
        let area = Rect {
            x: 2,
            y: 1,
            width: 10,
            height: 4,
        };
        let stacked = assign(
            Axis::Over,
            area,
            0,
            &[item(Layout::default(), 0), item(Layout::default(), 0)],
        );
        assert_eq!(stacked.areas, vec![area, area]);
    }
}
