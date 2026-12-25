/// Shared Win32 helpers isolated inside `ekip-desktop`:
/// - `ShellExecuteW` for safe URL opening without console flash
/// - `FlashWindowEx` for non-focus-stealing taskbar alerts
/// - `FindWindowW` lookup for the borderless Ekip window
pub fn capture_ekip_hwnd() -> Option<isize> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;
        let title: Vec<u16> = "Ekip — Private Voice & Text Chat\0".encode_utf16().collect();
        let hwnd = unsafe { FindWindowW(std::ptr::null(), title.as_ptr()) };
        if !hwnd.is_null() {
            return Some(hwnd as isize);
        }
        None
    }
    #[cfg(not(windows))]
    {
        None
    }
}

pub fn flash_taskbar_if_unfocused(ctx: &egui::Context, deafened: bool) {
    if deafened || ctx.input(|i| i.focused) {
        return;
    }
    #[cfg(windows)]
    {
        if let Some(hwnd_val) = capture_ekip_hwnd() {
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                FlashWindowEx, FLASHWINFO, FLASHW_TIMERNOFG, FLASHW_TRAY,
            };
            let info = FLASHWINFO {
                cbSize: std::mem::size_of::<FLASHWINFO>() as u32,
                hwnd: hwnd_val as windows_sys::Win32::Foundation::HWND,
                dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG,
                uCount: 3,
                dwTimeout: 0,
            };
            unsafe {
                FlashWindowEx(&info);
            }
        }
    }
}

pub fn open_url_safely(url: &str) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        let op: Vec<u16> = "open\0".encode_utf16().collect();
        let target: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                op.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            );
        }
    }
    #[cfg(not(windows))]
    {
        let _ = url;
    }
}
