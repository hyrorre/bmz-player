//! DXGI refuses to create a swapchain (`CreateSwapChainForHwnd` returns
//! `DXGI_ERROR_INVALID_CALL`) for a topmost window that covers its whole
//! monitor. winit makes an exclusive fullscreen window topmost, so a DX12
//! surface could never be created for one: startup fell back to borderless
//! fullscreen (or to Vulkan with the Auto backend), and a renderer recreated
//! after a device loss failed outright.
//!
//! The window drops the topmost style only while a new swapchain is created and
//! gets it back right after. Resizing the swapchain that already exists, as a
//! window mode change at run time does, is not affected.

use winit::window::Window;

/// Keeps the window non-topmost until dropped. A no-op outside Windows and for
/// windows that are not topmost.
pub(super) struct SwapchainTopmostSuspension {
    #[cfg(windows)]
    suspended: Option<windows_impl::Suspended>,
}

impl SwapchainTopmostSuspension {
    pub(super) fn begin(window: &Window) -> Self {
        #[cfg(windows)]
        {
            Self { suspended: windows_impl::begin(window) }
        }
        #[cfg(not(windows))]
        {
            let _ = window;
            Self {}
        }
    }
}

// Implemented on every OS: callers end the suspension with `drop`, which
// `clippy::drop_non_drop` rejects for a type without `Drop`.
impl Drop for SwapchainTopmostSuspension {
    fn drop(&mut self) {
        #[cfg(windows)]
        if let Some(suspended) = self.suspended.take() {
            suspended.restore();
        }
    }
}

#[cfg(windows)]
mod windows_impl {
    use windows_sys::Win32::{
        Foundation::HWND,
        UI::WindowsAndMessaging::{
            GWL_EXSTYLE, GetWindowLongW, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE,
            SWP_NOSIZE, SetWindowPos, WS_EX_TOPMOST,
        },
    };
    use winit::{
        raw_window_handle::{HasWindowHandle, RawWindowHandle},
        window::Window,
    };

    pub(super) struct Suspended {
        hwnd: HWND,
    }

    impl Suspended {
        pub(super) fn restore(self) {
            if set_topmost(self.hwnd, true) {
                tracing::info!("restored the topmost window style after creating the swapchain");
            } else {
                tracing::warn!(
                    error = %std::io::Error::last_os_error(),
                    "failed to restore the topmost window style after creating the swapchain"
                );
            }
        }
    }

    pub(super) fn begin(window: &Window) -> Option<Suspended> {
        let Ok(handle) = window.window_handle() else {
            return None;
        };
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return None;
        };
        suspend(handle.hwnd.get() as HWND)
    }

    pub(super) fn suspend(hwnd: HWND) -> Option<Suspended> {
        if !is_topmost(hwnd) {
            return None;
        }
        if !set_topmost(hwnd, false) {
            tracing::warn!(
                error = %std::io::Error::last_os_error(),
                "failed to drop the topmost window style for swapchain creation"
            );
            return None;
        }
        tracing::info!("dropped the topmost window style while creating the swapchain");
        Some(Suspended { hwnd })
    }

    pub(super) fn is_topmost(hwnd: HWND) -> bool {
        // SAFETY: reads the style of a window owned by this thread; a stale
        // handle only returns 0.
        let style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
        style & WS_EX_TOPMOST != 0
    }

    fn set_topmost(hwnd: HWND, topmost: bool) -> bool {
        let insert_after = if topmost { HWND_TOPMOST } else { HWND_NOTOPMOST };
        // SAFETY: changes only the z-order band of a window owned by this
        // thread; position, size and activation are left as they are.
        unsafe {
            SetWindowPos(hwnd, insert_after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE)
                != 0
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
        };

        struct TestWindow(HWND);

        impl Drop for TestWindow {
            fn drop(&mut self) {
                unsafe { DestroyWindow(self.0) };
            }
        }

        fn test_window(topmost: bool) -> TestWindow {
            let extra = if topmost { WS_EX_TOPMOST } else { 0 };
            // A hidden, non-activating tool window: it never covers the desktop.
            let hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | extra,
                    windows_sys::w!("STATIC"),
                    windows_sys::w!("BMZ swapchain topmost test"),
                    WS_POPUP,
                    -32000,
                    -32000,
                    64,
                    64,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                )
            };
            assert!(!hwnd.is_null());
            TestWindow(hwnd)
        }

        #[test]
        fn topmost_window_is_lowered_for_swapchain_creation_and_raised_again() {
            let window = test_window(true);
            assert!(is_topmost(window.0));
            let suspended = suspend(window.0).expect("topmost window is suspended");
            assert!(!is_topmost(window.0));
            suspended.restore();
            assert!(is_topmost(window.0));
        }

        #[test]
        fn window_that_is_not_topmost_is_left_alone() {
            let window = test_window(false);
            assert!(suspend(window.0).is_none());
            assert!(!is_topmost(window.0));
        }
    }
}
