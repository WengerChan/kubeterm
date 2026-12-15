//! Split-pane layout for a tab: a binary tree of pane leaves and draggable splits.
//!
//! Geometry is in window-local physical pixels, the same space the terminal canvas
//! blits into and winit reports pointer positions in. Keeping the tree and the
//! rectangle maths pure makes splitting, closing, focus neighbours and divider drags
//! testable without a window (design D6, section 5).

use crate::drag::{Point, Rect};

const MIN_RATIO: f32 = 0.05;

/// Which way a split lays its two children out. `Horizontal` puts them side by side
/// (the divider is vertical); `Vertical` stacks them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Orientation {
    Horizontal,
    Vertical,
}

/// Keyboard focus movement between panes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Layout {
    Empty,
    Leaf(u64),
    Split {
        id: u64,
        orientation: Orientation,
        ratio: f32,
        first: Box<Layout>,
        second: Box<Layout>,
    },
}

impl Layout {
    pub fn leaf(pane: u64) -> Layout {
        Layout::Leaf(pane)
    }

    /// Builds a split node from two subtrees (used when restoring a saved layout).
    pub fn split(
        split_id: u64,
        orientation: Orientation,
        ratio: f32,
        first: Layout,
        second: Layout,
    ) -> Layout {
        Layout::Split {
            id: split_id,
            orientation,
            ratio: ratio.clamp(MIN_RATIO, 1.0 - MIN_RATIO),
            first: Box::new(first),
            second: Box::new(second),
        }
    }

    /// Replaces the leaf for `pane` with a split holding the old pane and `new_pane`.
    pub fn split_pane(
        &mut self,
        pane: u64,
        orientation: Orientation,
        new_pane: u64,
        split_id: u64,
    ) -> bool {
        match self {
            Layout::Leaf(id) if *id == pane => {
                let old = std::mem::replace(self, Layout::Empty);
                *self = Layout::Split {
                    id: split_id,
                    orientation,
                    ratio: 0.5,
                    first: Box::new(old),
                    second: Box::new(Layout::Leaf(new_pane)),
                };
                true
            }
            Layout::Split { first, second, .. } => {
                first.split_pane(pane, orientation, new_pane, split_id)
                    || second.split_pane(pane, orientation, new_pane, split_id)
            }
            _ => false,
        }
    }

    /// Sets the ratio of the split with `split_id`; returns whether anything changed.
    pub fn set_ratio(&mut self, split_id: u64, ratio: f32) -> bool {
        let ratio = ratio.clamp(MIN_RATIO, 1.0 - MIN_RATIO);
        match self {
            Layout::Split {
                id,
                ratio: current,
                first,
                second,
                ..
            } => {
                if *id == split_id {
                    if (*current - ratio).abs() < 1e-6 {
                        false
                    } else {
                        *current = ratio;
                        true
                    }
                } else {
                    first.set_ratio(split_id, ratio) || second.set_ratio(split_id, ratio)
                }
            }
            _ => false,
        }
    }

    /// Removes the leaf for `pane`, collapsing its parent split onto the sibling.
    pub fn remove_pane(&mut self, pane: u64) {
        let old = std::mem::replace(self, Layout::Empty);
        if let Some(new_layout) = remove_from(old, pane) {
            *self = new_layout;
        }
    }

    pub fn contains(&self, pane: u64) -> bool {
        match self {
            Layout::Empty => false,
            Layout::Leaf(id) => *id == pane,
            Layout::Split { first, second, .. } => first.contains(pane) || second.contains(pane),
        }
    }

    pub fn any_pane(&self) -> Option<u64> {
        match self {
            Layout::Empty => None,
            Layout::Leaf(id) => Some(*id),
            Layout::Split { first, second, .. } => first.any_pane().or_else(|| second.any_pane()),
        }
    }
}

fn remove_from(layout: Layout, pane: u64) -> Option<Layout> {
    match layout {
        Layout::Empty => Some(Layout::Empty),
        Layout::Leaf(id) => {
            if id == pane {
                None
            } else {
                Some(Layout::Leaf(id))
            }
        }
        Layout::Split {
            id,
            orientation,
            ratio,
            first,
            second,
        } => {
            let removed_first = remove_from(*first, pane);
            let removed_second = remove_from(*second, pane);
            match (removed_first, removed_second) {
                (None, None) => None,
                (None, Some(second)) => Some(second),
                (Some(first), None) => Some(first),
                (Some(first), Some(second)) => Some(Layout::Split {
                    id,
                    orientation,
                    ratio,
                    first: Box::new(first),
                    second: Box::new(second),
                }),
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaneGeometry {
    pub id: u64,
    pub rect: Rect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DividerGeometry {
    pub split_id: u64,
    pub orientation: Orientation,
    /// The narrow strip between the children that receives pointer presses.
    pub rect: Rect,
    /// The whole area this split occupies (the ratio is relative to it).
    pub region: Rect,
    pub gap: i32,
}

impl DividerGeometry {
    /// The split ratio a pointer position at `point` would give.
    pub fn ratio_at(&self, point: Point) -> f32 {
        let usable = match self.orientation {
            Orientation::Horizontal => self.region.width - self.gap,
            Orientation::Vertical => self.region.height - self.gap,
        };
        let offset = match self.orientation {
            Orientation::Horizontal => point.x - self.region.x,
            Orientation::Vertical => point.y - self.region.y,
        };
        (offset as f32 / usable.max(1) as f32).clamp(MIN_RATIO, 1.0 - MIN_RATIO)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LayoutInfo {
    pub panes: Vec<PaneGeometry>,
    pub dividers: Vec<DividerGeometry>,
}

impl LayoutInfo {
    pub fn pane(&self, id: u64) -> Option<Rect> {
        self.panes
            .iter()
            .find(|geometry| geometry.id == id)
            .map(|geometry| geometry.rect)
    }

    pub fn pane_at(&self, point: Point) -> Option<u64> {
        self.panes
            .iter()
            .find(|geometry| geometry.rect.contains(point))
            .map(|geometry| geometry.id)
    }

    pub fn divider_at(&self, point: Point) -> Option<DividerGeometry> {
        self.dividers
            .iter()
            .find(|divider| divider.rect.contains(point))
            .copied()
    }
}

/// Lays the tree out inside `area` with `gap` physical pixels between children.
pub fn compute(root: &Layout, area: Rect, gap: i32) -> LayoutInfo {
    let mut info = LayoutInfo::default();
    walk(root, area, gap.max(0), &mut info);
    info
}

fn walk(layout: &Layout, area: Rect, gap: i32, out: &mut LayoutInfo) {
    match layout {
        Layout::Empty => {}
        Layout::Leaf(id) => out.panes.push(PaneGeometry {
            id: *id,
            rect: area,
        }),
        Layout::Split {
            id,
            orientation,
            ratio,
            first,
            second,
        } => match orientation {
            Orientation::Horizontal => {
                let usable = (area.width - gap).max(0);
                let first_width = ((usable as f32) * ratio).round() as i32;
                let first_width = first_width.clamp(0, usable);
                let first_rect = Rect {
                    x: area.x,
                    y: area.y,
                    width: first_width,
                    height: area.height,
                };
                let divider = Rect {
                    x: area.x + first_width,
                    y: area.y,
                    width: gap,
                    height: area.height,
                };
                let second_rect = Rect {
                    x: area.x + first_width + gap,
                    y: area.y,
                    width: usable - first_width,
                    height: area.height,
                };
                out.dividers.push(DividerGeometry {
                    split_id: *id,
                    orientation: *orientation,
                    rect: divider,
                    region: area,
                    gap,
                });
                walk(first, first_rect, gap, out);
                walk(second, second_rect, gap, out);
            }
            Orientation::Vertical => {
                let usable = (area.height - gap).max(0);
                let first_height = ((usable as f32) * ratio).round() as i32;
                let first_height = first_height.clamp(0, usable);
                let first_rect = Rect {
                    x: area.x,
                    y: area.y,
                    width: area.width,
                    height: first_height,
                };
                let divider = Rect {
                    x: area.x,
                    y: area.y + first_height,
                    width: area.width,
                    height: gap,
                };
                let second_rect = Rect {
                    x: area.x,
                    y: area.y + first_height + gap,
                    width: area.width,
                    height: usable - first_height,
                };
                out.dividers.push(DividerGeometry {
                    split_id: *id,
                    orientation: *orientation,
                    rect: divider,
                    region: area,
                    gap,
                });
                walk(first, first_rect, gap, out);
                walk(second, second_rect, gap, out);
            }
        },
    }
}

/// Scrollbar track and thumb inside a pane rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScrollbarGeometry {
    pub track: Rect,
    pub thumb: Rect,
}

/// Lays out a scrollbar along the right edge of `area` when there is scrollback.
/// `offset` follows the grid convention: 0 is the tail, `history` is the top.
pub fn scrollbar_geometry(
    area: Rect,
    width: i32,
    margin: i32,
    viewport_lines: usize,
    history: usize,
    offset: usize,
) -> Option<ScrollbarGeometry> {
    if history == 0 || viewport_lines == 0 || width <= 0 || area.height <= margin * 2 {
        return None;
    }
    let track = Rect {
        x: area.x + area.width - width,
        y: area.y + margin,
        width,
        height: area.height - margin * 2,
    };
    if track.height <= 0 {
        return None;
    }
    let total = (viewport_lines + history) as f32;
    let min_thumb = 16.min(track.height).max(1);
    let thumb_height = ((track.height as f32 * viewport_lines as f32 / total).round() as i32)
        .clamp(min_thumb, track.height);
    let travel = track.height - thumb_height;
    let offset = offset.min(history);
    let thumb_y =
        track.y + ((travel as f32) * ((history - offset) as f32 / history as f32)).round() as i32;
    let thumb = Rect {
        x: track.x,
        y: thumb_y,
        width,
        height: thumb_height,
    };
    Some(ScrollbarGeometry { track, thumb })
}

/// The scrollback offset (0 = tail) a drag to `pointer_y` would give when the thumb
/// is centered on the pointer.
pub fn scrollbar_offset(geometry: &ScrollbarGeometry, history: usize, pointer_y: i32) -> usize {
    if history == 0 {
        return 0;
    }
    let travel = geometry.track.height - geometry.thumb.height;
    if travel <= 0 {
        return 0;
    }
    let y = (pointer_y - geometry.track.y - geometry.thumb.height / 2).clamp(0, travel);
    let ratio = y as f32 / travel as f32;
    ((1.0 - ratio) * history as f32).round() as usize
}

/// The nearest pane in `direction` from `current`, by center distance with a
/// penalty for drifting off-axis.
pub fn neighbor(info: &LayoutInfo, current_id: u64, direction: Direction) -> Option<u64> {
    let current = info.pane(current_id)?;
    let cx = current.x as f32 + current.width as f32 / 2.0;
    let cy = current.y as f32 + current.height as f32 / 2.0;
    let mut best: Option<(f32, u64)> = None;
    for pane in &info.panes {
        if pane.id == current_id {
            continue;
        }
        let px = pane.rect.x as f32 + pane.rect.width as f32 / 2.0;
        let py = pane.rect.y as f32 + pane.rect.height as f32 / 2.0;
        let in_direction = match direction {
            Direction::Left => px < cx,
            Direction::Right => px > cx,
            Direction::Up => py < cy,
            Direction::Down => py > cy,
        };
        if !in_direction {
            continue;
        }
        let dx = (px - cx).abs();
        let dy = (py - cy).abs();
        let score = match direction {
            Direction::Left | Direction::Right => dx + dy * 4.0,
            Direction::Up | Direction::Down => dy + dx * 4.0,
        };
        if best
            .map(|(best_score, _)| score < best_score)
            .unwrap_or(true)
        {
            best = Some((score, pane.id));
        }
    }
    best.map(|(_, id)| id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area() -> Rect {
        Rect {
            x: 0,
            y: 30,
            width: 100,
            height: 60,
        }
    }

    #[test]
    fn a_horizontal_split_leaves_a_divider_between_the_panes() {
        let mut layout = Layout::leaf(1);
        assert!(layout.split_pane(1, Orientation::Horizontal, 2, 10));
        let info = compute(&layout, area(), 4);
        assert_eq!(info.panes.len(), 2);
        assert_eq!(
            info.pane(1),
            Some(Rect {
                x: 0,
                y: 30,
                width: 48,
                height: 60
            })
        );
        assert_eq!(
            info.pane(2),
            Some(Rect {
                x: 52,
                y: 30,
                width: 48,
                height: 60
            })
        );
        let divider = info.dividers[0];
        assert_eq!(
            divider.rect,
            Rect {
                x: 48,
                y: 30,
                width: 4,
                height: 60
            }
        );
        assert_eq!(info.pane_at(Point { x: 10, y: 40 }), Some(1));
        assert_eq!(info.pane_at(Point { x: 70, y: 40 }), Some(2));
        assert_eq!(info.pane_at(Point { x: 50, y: 40 }), None);
        assert_eq!(info.divider_at(Point { x: 50, y: 40 }), Some(divider));
    }

    #[test]
    fn a_vertical_split_stacks_the_panes() {
        let mut layout = Layout::leaf(1);
        assert!(layout.split_pane(1, Orientation::Vertical, 2, 10));
        let info = compute(&layout, area(), 4);
        assert_eq!(
            info.pane(1),
            Some(Rect {
                x: 0,
                y: 30,
                width: 100,
                height: 28
            })
        );
        assert_eq!(
            info.pane(2),
            Some(Rect {
                x: 0,
                y: 62,
                width: 100,
                height: 28
            })
        );
    }

    #[test]
    fn splitting_a_nested_pane_keeps_the_other_side_intact() {
        let mut layout = Layout::leaf(1);
        layout.split_pane(1, Orientation::Horizontal, 2, 10);
        layout.split_pane(2, Orientation::Vertical, 3, 11);
        let info = compute(&layout, area(), 4);
        assert_eq!(info.panes.len(), 3);
        assert_eq!(info.dividers.len(), 2);
        assert_eq!(info.pane(1).unwrap().height, 60);
        assert_eq!(info.pane(2).unwrap().y, 30);
        assert_eq!(info.pane(3).unwrap().y, 62);
        assert!(layout.contains(3));
    }

    #[test]
    fn removing_a_nested_pane_collapses_its_parent_split() {
        let mut layout = Layout::leaf(1);
        layout.split_pane(1, Orientation::Horizontal, 2, 10);
        layout.split_pane(2, Orientation::Vertical, 3, 11);
        layout.remove_pane(3);
        assert!(!layout.contains(3));
        assert!(layout.contains(1));
        assert!(layout.contains(2));
        let info = compute(&layout, area(), 4);
        assert_eq!(info.panes.len(), 2);
        assert_eq!(info.dividers.len(), 1);
        assert_eq!(info.pane(2).unwrap().height, 60);
        layout.remove_pane(1);
        assert!(!layout.contains(1));
        assert_eq!(compute(&layout, area(), 4).panes[0].id, 2);
        assert_eq!(compute(&layout, area(), 4).panes[0].rect, area());
    }

    #[test]
    fn removing_the_last_pane_leaves_the_layout_empty() {
        let mut layout = Layout::leaf(1);
        layout.remove_pane(1);
        assert_eq!(layout, Layout::Empty);
    }

    #[test]
    fn dragging_a_divider_changes_only_that_split_and_clamps() {
        let mut layout = Layout::leaf(1);
        layout.split_pane(1, Orientation::Horizontal, 2, 10);
        let info = compute(&layout, area(), 4);
        let divider = info.dividers[0];
        // 24 px into a 96 px usable width = 25%.
        let ratio = divider.ratio_at(Point { x: 24, y: 40 });
        assert!((ratio - 0.25).abs() < 1e-6);
        assert!(layout.set_ratio(10, ratio));
        let moved = compute(&layout, area(), 4);
        assert_eq!(moved.dividers[0].rect.x, 24);
        // Far outside clamps to 5%/95%, never to zero-width panes.
        assert!((divider.ratio_at(Point { x: -500, y: 40 }) - 0.05).abs() < 1e-6);
        assert!((divider.ratio_at(Point { x: 500, y: 40 }) - 0.95).abs() < 1e-6);
    }

    #[test]
    fn a_scrollbar_appears_only_with_history_and_moves_from_tail_to_top() {
        let pane = Rect {
            x: 10,
            y: 40,
            width: 200,
            height: 300,
        };
        assert!(scrollbar_geometry(pane, 6, 2, 30, 0, 0).is_none());
        let tail = scrollbar_geometry(pane, 6, 2, 30, 100, 0).unwrap();
        let top = scrollbar_geometry(pane, 6, 2, 30, 100, 100).unwrap();
        assert_eq!(tail.track.x, 204);
        assert_eq!(
            tail.thumb.y + tail.thumb.height,
            tail.track.y + tail.track.height
        );
        assert_eq!(top.thumb.y, top.track.y);
        assert!(tail.thumb.height >= 16);
        assert!(tail.thumb.height < tail.track.height);
    }

    #[test]
    fn dragging_the_scrollbar_thumb_maps_pointer_to_offset() {
        let pane = Rect {
            x: 0,
            y: 0,
            width: 100,
            height: 200,
        };
        let geometry = scrollbar_geometry(pane, 6, 2, 40, 60, 0).unwrap();
        let mid = geometry.track.y + geometry.track.height / 2;
        let offset = scrollbar_offset(&geometry, 60, mid);
        assert!((25..=35).contains(&offset), "midpoint offset was {offset}");
        assert_eq!(scrollbar_offset(&geometry, 60, -1000), 60);
        assert_eq!(scrollbar_offset(&geometry, 60, 10000), 0);
    }

    #[test]
    fn neighbours_are_the_nearest_pane_in_each_direction() {
        let mut layout = Layout::leaf(1);
        layout.split_pane(1, Orientation::Horizontal, 2, 10);
        layout.split_pane(2, Orientation::Vertical, 3, 11);
        let info = compute(&layout, area(), 4);
        // 1 is left of both 2 and 3; 2 is above 3.
        assert_eq!(neighbor(&info, 1, Direction::Right), Some(2));
        assert_eq!(neighbor(&info, 2, Direction::Down), Some(3));
        assert_eq!(neighbor(&info, 3, Direction::Up), Some(2));
        assert_eq!(neighbor(&info, 3, Direction::Left), Some(1));
        assert_eq!(neighbor(&info, 1, Direction::Left), None);
    }
}
