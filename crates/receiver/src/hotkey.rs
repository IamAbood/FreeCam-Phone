//! System-wide shortcuts (work while a call app has focus): Ctrl+Alt+P pause,
//! Ctrl+Alt+L flashlight / screen light, Ctrl+Alt+S switch camera, Ctrl+Alt+1/2/3 zoom, Ctrl+Alt+B blur,
//! Ctrl+Alt+F1/F2/F3 presets.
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

/// (key name, virtual-key code, what it does). The index is the hotkey id.
pub const KEYS: &[(&str, u32, &str)] = &[
    ("P", 0x50, "Pause camera (Be right back)"),
    ("L", 0x4C, "Flashlight / screen light"),
    ("S", 0x53, "Switch camera"),
    ("1", 0x31, "Zoom 1×"),
    ("2", 0x32, "Zoom 2×"),
    ("3", 0x33, "Zoom 3×"),
    ("B", 0x42, "Background blur on/off (phone browser)"),
    ("F1", 0x70, "Preset 1"),
    ("F2", 0x71, "Preset 2"),
    ("F3", 0x72, "Preset 3"),
];

pub fn spawn(shared: Arc<Shared>) {
    thread::spawn(move || {
        for (id, &(_, vk, _)) in KEYS.iter().enumerate() {
            // SAFETY: registers a thread hotkey (null window); no pointers are passed.
            // Failure (another app owns the combination) just leaves that key unused.
            let _ = unsafe {
                RegisterHotKey(
                    HWND::default(),
                    id as i32,
                    MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
                    vk,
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
                n @ 7..=9 => shared.use_preset((n - 6) as u8),
                _ => {}
            }
        }
    });
}
