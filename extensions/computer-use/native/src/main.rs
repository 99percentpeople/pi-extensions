#![deny(unsafe_code, unsafe_op_in_unsafe_fn)]

mod browser;
mod controls;
mod hud;
mod plan;
#[cfg(target_os = "linux")]
#[path = "platform/linux/mod.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[allow(unsafe_code)] // Quartz, AX, ScreenCaptureKit and AppKit bindings.
#[path = "platform/macos/mod.rs"]
mod platform;
#[cfg(windows)]
#[allow(unsafe_code)] // Win32 FFI is confined to this platform.
#[path = "platform/windows/mod.rs"]
mod platform;
mod protocol;
#[cfg(any(target_os = "macos", test))]
mod quartz;
mod receiver;

#[cfg(unix)]
mod unix;

#[cfg(all(test, not(windows)))]
#[path = "platform/windows/editor/mod.rs"]
mod windows_editor;
#[cfg(any(windows, test))]
#[path = "platform/windows/keys.rs"]
mod windows_keys;
#[cfg(any(windows, test))]
#[path = "platform/windows/paste.rs"]
mod windows_paste;

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
compile_error!("The native desktop helper supports Linux X11, macOS and Windows");

use anyhow::{Result, bail};
use std::{env, io, process::ExitCode, sync::Arc};

fn run() -> Result<()> {
    let cancelled = Arc::default();
    #[cfg(unix)]
    unix::watch_signals(Arc::clone(&cancelled))?;
    let serve = match env::args().nth(1).as_deref() {
        Some("overlay") => return platform::overlay(&cancelled),
        Some("serve") => true,
        Some("once") => false,
        Some("version") => {
            println!("pi-computer {} PI1", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        _ => bail!("Usage: pi-computer serve|once|overlay|version"),
    };
    protocol::run(io::stdin().lock(), io::stdout().lock(), serve, |request| {
        match request {
            protocol::Command::Desktop(req) => platform::execute(*req, &cancelled, serve),
            // No display is needed for a dedicated headless debugging profile.
            protocol::Command::Browser(query) => browser::execute(query, &cancelled),
        }
    })
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
