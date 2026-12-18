//! Emergency stop on the indicator's message-loop thread. Observe only Esc;
//! never consume input, store key history, or send key data to the worker.
use crate::windows_keys::EscapeState;
use std::{
    cell::Cell,
    ptr::{null, null_mut},
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::{LPARAM, LRESULT, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE},
        WindowsAndMessaging::*,
    },
};

thread_local! {
    static TAG: Cell<usize> = const { Cell::new(0) };
    static STATE: Cell<EscapeState> = Cell::new(EscapeState::default());
}

// WH_KEYBOARD_LL runs on the thread that installed it, before asynchronous
// key state changes. Do no I/O or blocking work in this callback.
unsafe extern "system" fn observe(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && l != 0 {
        let event = unsafe { &*(l as *const KBDLLHOOKSTRUCT) };
        if event.vkCode == u32::from(VK_ESCAPE) {
            let mut state = STATE.get();
            state.observe(
                TAG.get(),
                event.dwExtraInfo,
                event.flags & LLKHF_INJECTED != 0,
                event.flags & LLKHF_UP != 0,
                Instant::now(),
            );
            STATE.set(state);
        }
    }
    unsafe { CallNextHookEx(null_mut(), code, w, l) }
}

pub(super) struct Monitor(HHOOK);
impl Monitor {
    pub(super) fn new(tag: usize, preview: bool) -> Self {
        TAG.set(tag);
        STATE.set(EscapeState::default());
        // Preview never sends keys. If the observer cannot be installed, keep
        // the original conservative Esc polling, including synthetic presses.
        if preview {
            return Self(null_mut());
        }
        Self(unsafe {
            SetWindowsHookExW(WH_KEYBOARD_LL, Some(observe), GetModuleHandleW(null()), 0)
        })
    }
    pub(super) fn stopped(&self) -> bool {
        let down = unsafe { GetAsyncKeyState(VK_ESCAPE.into()) } < 0;
        STATE.get().stop(down, Instant::now())
    }
}
impl Drop for Monitor {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                UnhookWindowsHookEx(self.0);
            }
        }
    }
}
