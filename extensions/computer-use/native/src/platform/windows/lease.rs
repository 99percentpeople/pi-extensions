//! Session-local worker/HUD state. The PID at offset 28 identifies the owner:
//! a mapped view by itself can outlive a killed indicator.
use anyhow::{Result, ensure};
use std::{
    ops::Deref,
    ptr::{null, null_mut},
    sync::atomic::{AtomicI32, AtomicI64, AtomicU32, Ordering::SeqCst},
};
use windows_sys::Win32::{
    Foundation::*,
    System::{Memory::*, Performance::*, Threading::*},
};

#[repr(C)]
pub struct State {
    pub alive: AtomicU32,
    pub release: AtomicU32,
    pub capture: AtomicU32,
    pub pulse: AtomicU32,
    pub modifiers: AtomicU32,
    pub x: AtomicI32,
    pub y: AtomicI32,
    pid: AtomicU32,
    pub stamp: AtomicI64,
}
const _: () = assert!(size_of::<State>() == 40 && std::mem::offset_of!(State, stamp) == 32);

pub struct Lease {
    mapping: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    owner: HANDLE,
    pub escape_tag: usize,
}

impl Deref for Lease {
    type Target = State;
    fn deref(&self) -> &State {
        // MapViewOfFile returns page-aligned storage of at least size_of::<State>().
        // Only atomic integers are shared; the view lives until this Lease drops.
        unsafe { &*self.view.Value.cast::<State>() }
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        unsafe {
            if !self.owner.is_null() {
                CloseHandle(self.owner);
            }
            UnmapViewOfFile(self.view);
            CloseHandle(self.mapping);
        }
    }
}
impl Lease {
    pub fn open(id: &str) -> Result<Self> {
        Self::map(id, false)
    }
    pub fn create(id: &str) -> Result<Self> {
        Self::map(id, true)
    }

    fn map(id: &str, create: bool) -> Result<Self> {
        ensure!(
            id.len() == 32
                && id
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
            "Invalid indicator ID"
        );
        let name: Vec<_> = format!("Local\\PiComputerUse-{id}\0")
            .encode_utf16()
            .collect();
        let size = size_of::<State>();
        let access = FILE_MAP_READ | FILE_MAP_WRITE;
        let mut lease = unsafe {
            let handle = if create {
                let h = CreateFileMappingW(
                    INVALID_HANDLE_VALUE,
                    null(),
                    PAGE_READWRITE,
                    0,
                    size as u32,
                    name.as_ptr(),
                );
                if !h.is_null() && GetLastError() == ERROR_ALREADY_EXISTS {
                    CloseHandle(h);
                    anyhow::bail!("Indicator ID already in use");
                }
                h
            } else {
                OpenFileMappingW(access, 0, name.as_ptr())
            };
            ensure!(
                !handle.is_null(),
                "Computer control stopped: indicator unavailable"
            );
            let view = MapViewOfFile(handle, access, 0, 0, size);
            if view.Value.is_null() {
                CloseHandle(handle);
                anyhow::bail!("Cannot map indicator state");
            }
            Self {
                mapping: handle,
                view,
                owner: null_mut(),
                escape_tag: crate::windows_keys::escape_tag(id),
            }
        };
        if create {
            lease.pid.store(unsafe { GetCurrentProcessId() }, SeqCst);
        } else {
            lease.owner = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, lease.pid.load(SeqCst)) };
            lease.check()?;
        }
        Ok(lease)
    }
    // Preserve the first stop reason for workers already holding the mapping.
    // A worker can observe revocation before Pi sees the HUD's stdout.
    pub fn revoke(&self) {
        let _ = self.alive.compare_exchange(1, 0, SeqCst, SeqCst);
    }
    pub const ESC: u32 = 2;
    pub const DESKTOP_LOST: u32 = 3;
    pub fn check(&self) -> Result<()> {
        let status = self.alive.load(SeqCst);
        match status {
            Self::ESC => anyhow::bail!("Computer control stopped: Esc"),
            Self::DESKTOP_LOST => anyhow::bail!(
                "Windows desktop unavailable: session locked, disconnected or switched"
            ),
            _ => (),
        }
        ensure!(
            status == 1
                && !self.owner.is_null()
                && unsafe { WaitForSingleObject(self.owner, 0) } == WAIT_TIMEOUT,
            "Computer control stopped"
        );
        Ok(())
    }
}

pub fn timestamp() -> i64 {
    let mut stamp = 0;
    unsafe {
        QueryPerformanceCounter(&mut stamp);
    }
    stamp
}
pub fn frequency() -> Result<f64> {
    let mut hz = 0;
    ensure!(
        unsafe { QueryPerformanceFrequency(&mut hz) } != 0 && hz > 0,
        "Missing performance clock"
    );
    Ok(hz as f64)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn live_mapping_revokes_existing_clients_and_rejects_duplicate_owners() {
        let id = format!("{:032x}", std::process::id());
        let state = Lease::create(&id).unwrap();
        assert!(Lease::create(&id).is_err());
        assert!(Lease::open(&id).is_err());
        state.alive.store(1, SeqCst);
        let client = Lease::open(&id).unwrap();
        client.pulse.store(1, SeqCst);
        assert_eq!(state.pulse.swap(0, SeqCst), 1);
        assert_eq!(state.escape_tag, client.escape_tag);
        state.alive.store(Lease::ESC, SeqCst);
        state.revoke();
        assert!(
            client
                .check()
                .unwrap_err()
                .to_string()
                .contains("stopped: Esc")
        );
        state.alive.store(Lease::DESKTOP_LOST, SeqCst);
        state.revoke();
        assert!(
            client
                .check()
                .unwrap_err()
                .to_string()
                .contains("Windows desktop unavailable")
        );
        state.alive.store(1, SeqCst);
        state.revoke();
        assert!(client.check().is_err());
        drop(client);
        drop(state);
        assert!(Lease::open(&id).is_err());
    }
}
