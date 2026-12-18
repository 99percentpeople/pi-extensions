//! Never open, activate or switch to a different desktop. All handles from
//! GetThreadDesktop/GetProcessWindowStation are borrowed from this process.
use anyhow::{Result, ensure};
use std::{
    cell::Cell,
    ptr::null_mut,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    System::{
        RemoteDesktop::*,
        StationsAndDesktops::*,
        Threading::{GetCurrentProcessId, GetCurrentThreadId},
    },
    UI::{HiDpi::*, WindowsAndMessaging::WSF_VISIBLE},
};

pub struct Session {
    pub id: u32,
    next_check: Cell<Instant>,
}

pub fn current_id(expected: Option<u32>) -> Result<u32> {
    let mut id = 0;
    ensure!(
        unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut id) } != 0 && id != 0,
        "Windows desktop unavailable: run in the logged-in user's interactive session, not Session 0."
    );
    ensure!(
        expected.is_none_or(|pinned| pinned == id),
        "Windows desktop unavailable: Windows session changed. Reconnect to the original desktop."
    );
    Ok(id)
}

fn active(info: &WTSINFOEXW, expected: u32) -> bool {
    if expected == 0 || info.Level != 1 {
        return false;
    }
    // The level selects the active member of the WTS union.
    let data = unsafe { &info.Data.WTSInfoExLevel1 };
    data.SessionId == expected
        && data.SessionState == WTSActive
        && data.SessionFlags == WTS_SESSIONSTATE_UNLOCK as i32
}

impl Session {
    pub fn begin(expected: Option<u32>) -> Result<Self> {
        let id = current_id(expected)?;
        let mut station = USEROBJECTFLAGS::default();
        let mut name = [0u16; 64];
        let mut needed = 0;
        // Each buffer has exactly the type and byte count required by its UOI selector.
        unsafe {
            ensure!(
                GetUserObjectInformationW(
                    GetProcessWindowStation(),
                    UOI_FLAGS,
                    (&mut station as *mut USEROBJECTFLAGS).cast(),
                    size_of_val(&station) as u32,
                    &mut needed
                ) != 0
                    && station.dwFlags & WSF_VISIBLE as u32 != 0,
                "Windows desktop unavailable: non-interactive window station."
            );
            ensure!(
                GetUserObjectInformationW(
                    GetThreadDesktop(GetCurrentThreadId()),
                    UOI_NAME,
                    name.as_mut_ptr().cast(),
                    size_of_val(&name) as u32,
                    &mut needed
                ) != 0
                    && super::wide(&name).eq_ignore_ascii_case("Default"),
                "Windows desktop unavailable: expected the user's Default desktop."
            );
            ensure!(
                !SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_null(),
                "Per-monitor DPI awareness unavailable. Windows 10 1703 or newer required."
            );
        }
        let session = Self {
            id,
            next_check: Cell::new(Instant::now()),
        };
        session.check()?;
        Ok(session)
    }

    pub fn check(&self) -> Result<()> {
        let mut input: i32 = 0;
        let mut bytes = 0;
        // UOI_IO must be checked even between cached WTS checks, including
        // during gestures. A secure desktop can become active at any time.
        ensure!(
            unsafe {
                GetUserObjectInformationW(
                    GetThreadDesktop(GetCurrentThreadId()),
                    UOI_IO,
                    (&mut input as *mut i32).cast(),
                    4,
                    &mut bytes,
                )
            } != 0
                && input != 0,
            "Windows desktop unavailable: desktop switched, locked or secure. Return to the unlocked desktop."
        );
        let now = Instant::now();
        if now < self.next_check.get() {
            return Ok(());
        }
        let mut buffer = null_mut();
        ensure!(
            unsafe {
                WTSQuerySessionInformationW(
                    WTS_CURRENT_SERVER_HANDLE,
                    self.id,
                    WTSSessionInfoEx,
                    &mut buffer,
                    &mut bytes,
                )
            } != 0
                && !buffer.is_null(),
            "Windows desktop unavailable: cannot verify Windows session state."
        );
        // WTS owns the buffer. Verify its length and union discriminator before
        // reading the level-one record, and free it even for an invalid state.
        let unlocked = unsafe {
            let info = buffer.cast::<WTSINFOEXW>();
            let valid = bytes as usize >= size_of::<WTSINFOEXW>() && active(&*info, self.id);
            WTSFreeMemory(buffer.cast());
            valid
        };
        ensure!(
            unlocked,
            "Windows desktop unavailable: session is disconnected, locked or unlock state is unknown."
        );
        self.next_check.set(now + Duration::from_millis(100));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn require_known_unlocked_active_session() {
        let mut info = WTSINFOEXW {
            Level: 1,
            Data: WTSINFOEX_LEVEL_W {
                WTSInfoExLevel1: WTSINFOEX_LEVEL1_W {
                    SessionId: 7,
                    SessionState: WTSActive,
                    SessionFlags: WTS_SESSIONSTATE_UNLOCK as i32,
                    ..Default::default()
                },
            },
        };
        assert!(active(&info, 7));
        assert!(!active(&info, 8));
        info.Level = 2;
        assert!(!active(&info, 7));
        info.Level = 1;
        info.Data.WTSInfoExLevel1.SessionState = WTSDisconnected;
        assert!(!active(&info, 7));
        info.Data.WTSInfoExLevel1.SessionState = WTSActive;
        for flags in [0, -1, 2] {
            info.Data.WTSInfoExLevel1.SessionFlags = flags;
            assert!(!active(&info, 7));
        }
        info.Data.WTSInfoExLevel1.SessionFlags = WTS_SESSIONSTATE_UNLOCK as i32;
        info.Data.WTSInfoExLevel1.SessionId = 0;
        assert!(!active(&info, 0));
    }
}
