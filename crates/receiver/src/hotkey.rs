//! System-wide shortcuts (work while a call app has focus): Ctrl+Alt+P pause,
//! Ctrl+Alt+L flashlight / screen light, Ctrl+Alt+S switch camera, Ctrl+Alt+1/2/3 zoom, Ctrl+Alt+B blur.
//! FFI boundary module: RegisterHotKey posts WM_HOTKEY to this thread's queue.

use crate::conn::Shared;
use protocol::Control;
use std::sync::Arc;
use std::thread;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
};
use windows::Win32::UI::WindowsAndMessaging::{GetMessageW, MSG, WM_HOTKEY};

/// (key, what it says in Settings). The index is the hotkey id.
pub const KEYS: &[(char, &str)] = &[
    ('P', "Pause camera (Be right back)"),
    ('L', "Flashlight / screen light"),
    ('S', "Switch camera"),
    ('1', "Zoom 1×"),
    ('2', "Zoom 2×"),
    ('3', "Zoom 3×"),
    ('B', "Background blur (phone browser)"),
];

pub fn spawn(shared: Arc<Shared>) {
    thread::spawn(move || {
        for (id, &(key, _)) in KEYS.iter().enumerate() {
            // SAFETY: registers a thread hotkey (null window); no pointers are passed.
            // Failure (another app owns the combination) just leaves that key unused.
            let _ = unsafe {
                RegisterHotKey(
                    HWND::default(),
                    id as i32,
                    MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
                    key as u32,
                )
            };
        }
        let mut msg = MSG::default();
        // SAFETY: `msg` is a valid, exclusively borrowed MSG for each call; the loop
        // ends when GetMessageW returns 0 (WM_QUIT) or -1 (error).
        while unsafe { GetMessageW(&mut msg, HWND::default(), 0, 0) }.0 > 0 {
            if msg.message != WM_HOTKEY {
                continue;
            }
            match msg.wParam.0 {
                0 => shared.toggle_pause(),
                1 => shared.toggle_torch(),
                2 => shared.send(Control::SwitchCamera),
                n @ 3..=5 => shared.set_zoom((n - 2) as f32),
                6 => shared.toggle_blur(),
                _ => {}
            }
        }
    });
}
