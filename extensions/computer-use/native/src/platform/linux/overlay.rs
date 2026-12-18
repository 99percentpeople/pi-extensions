//! The HUD runs on a separate X connection in its own process. A control
//! datagram keeps the watchdog independent of both the worker and SSH stdin.
mod layers;

use super::{Desktop, check_display, lease_dir};
use crate::{
    hud::{Follower, Frame},
    protocol::{Rect, read_message},
    unix::{Indicator as Request, LIFETIME, Lease, PREVIEW, PULSE, TICK, control, now},
};
use anyhow::{Context, Result, ensure};
use layers::Layers;
use std::{
    env, fs,
    io::{self, Write},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Instant,
};
use x11rb::{connection::Connection, protocol::xproto as x};

pub fn overlay(cancelled: &AtomicBool) -> Result<()> {
    let request = read_message(&mut io::stdin().lock())?.context("Missing indicator request")?;
    match request {
        Request::Renew { lease } => control(&lease, b"renew"),
        Request::Dismiss { lease } => control(&lease, b"dismiss"),
        Request::Overlay {
            lease,
            remote,
            mut monitors,
            preview,
            path,
        } => {
            check_display(remote, &env::var("DISPLAY").unwrap_or_default())?;
            ensure!(
                !preview || !path.is_empty(),
                "Missing indicator preview path"
            );
            let d = Desktop::connect(cancelled)?;
            let mut active: Vec<_> = d
                .monitors()?
                .into_iter()
                .map(|m| Rect {
                    x: m.x,
                    y: m.y,
                    width: m.width,
                    height: m.height,
                })
                .collect();
            let order = |r: &Rect| (r.x, r.y, r.width, r.height);
            active.sort_by_key(order);
            monitors.sort_by_key(order);
            ensure!(
                active == monitors,
                "Monitor layout changed. Run status again."
            );
            let lease = Lease::create(lease_dir(&lease)?)?;
            let mut layers = Layers::new(&d, preview)?;
            for m in monitors {
                layers.monitor(m)?;
            }
            let result = run(&d, &lease, &mut layers, preview, &path);
            // Revoke input before dropping windows or restoring the system tip.
            drop(lease);
            result
        }
    }
}

fn escape_code(d: &Desktop) -> Result<u8> {
    let setup = d.conn.setup();
    let first = setup.min_keycode;
    let mapping =
        x::get_keyboard_mapping(&d.conn, first, setup.max_keycode - first + 1)?.reply()?;
    ensure!(mapping.keysyms_per_keycode != 0, "Empty X11 keyboard map");
    let index = mapping
        .keysyms
        .chunks_exact(mapping.keysyms_per_keycode.into())
        .position(|row| row[0] == xkeysym::key::Escape)
        .context("Escape key unavailable on the X11 keyboard")?;
    Ok(first + index as u8)
}

fn run(
    d: &Desktop,
    lease: &Lease,
    layers: &mut Layers,
    preview: bool,
    path: &[Frame],
) -> Result<()> {
    let mut output = io::stdout().lock();
    let mut escape = escape_code(d)?;
    let start = Instant::now();
    let mut expiry = start + if preview { PREVIEW } else { LIFETIME };
    let mut pulse = start;
    let mut ready = false;
    let mut following = !preview;
    let initial = d.cursor()?;
    let mut follower = Follower::new(initial, now());
    let marker = lease.dir.join("sending-escape");
    while !d.cancelled.load(Ordering::Relaxed) && lease.active(&mut expiry, preview)? {
        // Poll just Escape; the HUD never grabs keyboard focus or consumes
        // application events. Only a short synthetic Escape is exempt.
        let keys = x::query_keymap(&d.conn)?.reply()?.keys;
        if keys[(escape / 8) as usize] & (1 << (escape % 8)) != 0 {
            let synthetic = marker
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age < PULSE);
            if !synthetic {
                fs::remove_file(lease.dir.join("hud"))?;
                writeln!(output, "PI-HUD-ESC")?;
                output.flush()?;
                return Ok(());
            }
        }
        let real = d.cursor()?;
        following |= initial != real;
        let frame = if following {
            follower.follow(real, now(), || lease.jump())
        } else {
            path[(start.elapsed().as_secs_f64() * 60.0) as usize % path.len()]
        };
        layers.position(frame, following)?;
        if Instant::now() >= pulse {
            layers.keep_above()?;
            if ready {
                escape = escape_code(d)?;
                writeln!(output, ".")?;
            } else {
                fs::write(lease.dir.join("layers"), serde_json::to_vec(layers.ids())?)?;
                writeln!(output, "PI-HUD-READY")?;
                ready = true;
            }
            output.flush()?;
            pulse = Instant::now() + PULSE;
        }
        thread::sleep(TICK);
    }
    Ok(())
}
