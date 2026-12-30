//! Read the normal rectangle even if the window changed mode before the last
//! move or resize event reached the application.
#![allow(unsafe_code)]

use crate::core::{Point, Rectangle, Size};
use crate::runtime::window::Placement;
use windows_sys::Win32::{
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow},
    UI::WindowsAndMessaging::{GetWindowPlacement, WINDOWPLACEMENT, WPF_RESTORETOMAXIMIZED},
};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

pub(super) fn normal_bounds(
    window: &winit::window::Window,
    scale: f64,
    minimized: bool,
) -> Option<Placement> {
    // The saved rectangle includes the frame. Only borderless windows have
    // the same normal inner and outer size.
    if window.is_decorated() {
        return None;
    }
    let RawWindowHandle::Win32(handle) = window.window_handle().ok()?.as_raw() else {
        return None;
    };
    let hwnd = handle.hwnd.get() as _;
    let mut placement = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    let mut monitor = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: The borrowed window owns the handle throughout both calls.
    unsafe {
        if GetWindowPlacement(hwnd, &mut placement) == 0
            || GetMonitorInfoW(
                MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST),
                &mut monitor,
            ) == 0
        {
            return None;
        }
    }

    // rcNormalPosition uses work area coordinates. Iced moves windows using
    // desktop coordinates, including any taskbar at the top or left.
    let rect = placement.rcNormalPosition;
    if rect.right <= rect.left || rect.bottom <= rect.top {
        return None;
    }
    let x = rect.left + (monitor.rcWork.left - monitor.rcMonitor.left);
    let y = rect.top + (monitor.rcWork.top - monitor.rcMonitor.top);
    let dpi = window.scale_factor() as f32;
    let position = Point::new(x as f32 / dpi, y as f32 / dpi);
    let size = Size::new(
        (rect.right - rect.left) as f32 / scale as f32,
        (rect.bottom - rect.top) as f32 / scale as f32,
    );
    if !minimized || placement.flags & WPF_RESTORETOMAXIMIZED != 0 {
        Some(Placement::Maximized(Some(Rectangle::new(position, size))))
    } else {
        Some(Placement::Windowed {
            position: Some(position),
            size,
        })
    }
}
