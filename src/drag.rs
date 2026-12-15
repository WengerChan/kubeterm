//! Pure geometry for Chrome-style tab dragging across windows.
//!
//! The window loop owns the OS windows; this module only answers the question that
//! egui cannot: given the pointer and every window's client rectangle, what should
//! happen if a tab is dropped here? Keeping it pure makes the rule testable without
//! a desktop (design D6, section 7.4).

/// A point in physical screen pixels (the same space winit and the Windows cursor
/// use for window positions).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

/// A window's client area in physical screen pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub fn contains(&self, point: Point) -> bool {
        point.x >= self.x
            && point.x < self.x + self.width
            && point.y >= self.y
            && point.y < self.y + self.height
    }

    /// The top strip where tabs live, in the same physical pixels.
    pub fn tab_bar(&self, bar_px: i32) -> Rect {
        Rect {
            x: self.x,
            y: self.y,
            width: self.width,
            height: bar_px.clamp(0, self.height),
        }
    }
}

/// One window as the hit test sees it. `id` is the app's own window number, not a
/// winit `WindowId`, so this type stays independent of the event loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowArea {
    pub id: u64,
    pub rect: Rect,
    pub tab_bar_px: i32,
}

/// What a drop at the pointer means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropTarget {
    /// Over the same window (bar or body), or over another window's terminal: the
    /// tab stays where it was.
    Stay,
    /// Over another window's tab bar: move the tab into that window.
    Merge(u64),
    /// Outside every window: the tab gets a new window at the pointer.
    NewWindow,
}

/// Decides where a dragged tab lands.
///
/// `areas` is ordered bottom-to-top (the last window is the topmost), so an
/// overlapping window receives the drop. A window body is not a drop target: the
/// design's rule is "tab bar merges, outside creates a window, anywhere else does
/// nothing" (section 7.4).
pub fn hit_test(pointer: Point, source: u64, areas: &[WindowArea]) -> DropTarget {
    for area in areas.iter().rev() {
        if !area.rect.contains(pointer) {
            continue;
        }
        let in_tab_bar = area.rect.tab_bar(area.tab_bar_px).contains(pointer);
        if !in_tab_bar {
            return DropTarget::Stay;
        }
        if area.id == source {
            return DropTarget::Stay;
        }
        return DropTarget::Merge(area.id);
    }
    DropTarget::NewWindow
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(id: u64, x: i32, y: i32, width: i32, height: i32) -> WindowArea {
        WindowArea {
            id,
            rect: Rect {
                x,
                y,
                width,
                height,
            },
            tab_bar_px: 30,
        }
    }

    #[test]
    fn dropping_outside_every_window_opens_a_new_one() {
        let windows = [area(1, 0, 0, 800, 600)];
        assert_eq!(
            hit_test(Point { x: 900, y: 10 }, 1, &windows),
            DropTarget::NewWindow
        );
    }

    #[test]
    fn dropping_on_another_windows_tab_bar_merges_into_it() {
        let windows = [area(1, 0, 0, 800, 600), area(2, 820, 0, 800, 600)];
        assert_eq!(
            hit_test(Point { x: 850, y: 12 }, 1, &windows),
            DropTarget::Merge(2)
        );
    }

    #[test]
    fn dropping_on_another_windows_body_keeps_the_tab_in_place() {
        let windows = [area(1, 0, 0, 800, 600), area(2, 820, 0, 800, 600)];
        assert_eq!(
            hit_test(Point { x: 850, y: 200 }, 1, &windows),
            DropTarget::Stay
        );
    }

    #[test]
    fn dropping_on_the_source_windows_bar_is_a_no_op() {
        let windows = [area(1, 0, 0, 800, 600)];
        assert_eq!(
            hit_test(Point { x: 100, y: 10 }, 1, &windows),
            DropTarget::Stay
        );
    }

    #[test]
    fn the_topmost_window_receives_an_overlapping_drop() {
        let windows = [area(1, 0, 0, 800, 600), area(2, 500, 0, 800, 600)];
        // Still the source's strip in the first window, but window 2 is on top.
        assert_eq!(
            hit_test(Point { x: 550, y: 10 }, 1, &windows),
            DropTarget::Merge(2)
        );
    }

    #[test]
    fn the_edges_are_half_open_like_windows_rectangles() {
        let windows = [area(1, 0, 0, 800, 600)];
        assert_eq!(
            hit_test(Point { x: 800, y: 10 }, 1, &windows),
            DropTarget::NewWindow
        );
        assert_eq!(
            hit_test(Point { x: 799, y: 29 }, 1, &windows),
            DropTarget::Stay
        );
        // Just below the 30px tab bar is the terminal body.
        let other = [area(1, 0, 0, 800, 600), area(2, 820, 0, 800, 600)];
        assert_eq!(
            hit_test(Point { x: 850, y: 30 }, 1, &other),
            DropTarget::Stay
        );
    }

    #[test]
    fn a_zero_height_tab_bar_never_accepts_a_merge() {
        let mut target = area(2, 820, 0, 800, 600);
        target.tab_bar_px = 0;
        let windows = [area(1, 0, 0, 800, 600), target];
        assert_eq!(
            hit_test(Point { x: 850, y: 0 }, 1, &windows),
            DropTarget::Stay
        );
    }
}
