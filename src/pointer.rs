//! Global pointer state for dragging across windows.
//!
//! winit delivers mouse events per window: once the pointer leaves the window that
//! started a drag, no window owns the motion (and a release outside every window may
//! never arrive at all). Windows' own cursor position and button state are the
//! reliable source while a drag is in flight; other platforms use the last position
//! from winit events.

/// Cursor position (physical screen pixels) and whether the primary button is held.
#[cfg(windows)]
pub fn global_pointer() -> Option<(i32, i32, bool)> {
    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }
    unsafe extern "system" {
        fn GetCursorPos(point: *mut Point) -> i32;
        fn GetAsyncKeyState(vkey: i32) -> i16;
    }
    let mut point = Point { x: 0, y: 0 };
    let ok = unsafe { GetCursorPos(&mut point) };
    if ok == 0 {
        return None;
    }
    // VK_LBUTTON: the high bit is set while the button is down. GetAsyncKeyState
    // works even when no window of ours has focus, which is the point.
    let down = unsafe { GetAsyncKeyState(0x01) } < 0;
    Some((point.x, point.y, down))
}

#[cfg(not(windows))]
pub fn global_pointer() -> Option<(i32, i32, bool)> {
    None
}
