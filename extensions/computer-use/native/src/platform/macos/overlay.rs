//! AppKit runs only in this process, on its main thread. None of the panels
//! activate the app, receive keystrokes or intercept pointer events.
use super::{Monitor, capture::bitmap, cg_rect, cursor, input, layout, monitors, session};
use crate::{
    hud::{Follower, Frame, art},
    protocol::{Rect, read_message},
    quartz::Layers,
    unix::{Indicator, LIFETIME, Lease, PREVIEW, PULSE, TICK, control, lease_dir, now},
};
use anyhow::{Context, Result, ensure};
use objc2::{
    AnyThread, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::{Retained, autoreleasepool},
    runtime::AnyObject,
};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSColor, NSImage,
    NSImageScaling, NSImageView, NSPanel, NSStatusWindowLevel, NSView,
    NSWindowCollectionBehavior as Behavior, NSWindowStyleMask as Style,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::*;
use objc2_foundation::{NSDate, NSRunLoop};
use std::{
    fs,
    io::{self, Write},
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};
use tiny_skia::Pixmap;

define_class!(
    // SAFETY: No ivars or destructor. All three selectors have NSWindow's
    // original signatures. Let the tip cross the screen and menu bar edges.
    #[unsafe(super = NSPanel)]
    #[thread_kind = MainThreadOnly]
    struct IndicatorPanel;
    impl IndicatorPanel {
        #[unsafe(method(canBecomeKeyWindow))]
        fn key(&self) -> bool { false }
        #[unsafe(method(canBecomeMainWindow))]
        fn main(&self) -> bool { false }
        #[unsafe(method(constrainFrameRect:toScreen:))]
        fn unconstrained(&self, frame:CGRect, _screen:*mut AnyObject) -> CGRect { frame }
    }
);

struct Panel(Retained<IndicatorPanel>);
impl Panel {
    fn new(mtm: MainThreadMarker, frame: CGRect, view: &NSView) -> Self {
        let style = Style::Borderless | Style::NonactivatingPanel;
        // NSPanel's designated initializer, inherited without extra ivars.
        let panel: Retained<IndicatorPanel> = unsafe {
            msg_send![IndicatorPanel::alloc(mtm),
            initWithContentRect:frame, styleMask:style, backing:NSBackingStoreType::Buffered, defer:false]
        };
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setOpaque(false);
        panel.setHasShadow(false);
        panel.setHidesOnDeactivate(false);
        panel.setIgnoresMouseEvents(true);
        panel.setLevel(NSStatusWindowLevel);
        panel.setCollectionBehavior(
            Behavior::CanJoinAllSpaces
                | Behavior::Stationary
                | Behavior::FullScreenAuxiliary
                | Behavior::IgnoresCycle,
        );
        panel.setContentView(Some(view));
        panel.orderFrontRegardless();
        panel.displayIfNeeded();
        Self(panel)
    }
    fn screen(mtm: MainThreadMarker, area: Rect, primary: i32) -> Result<Self> {
        let (w, h) = (area.width, area.height);
        let frame = cg_rect(
            area.x.into(),
            primary - i32::from(area.y) - i32::from(h),
            w,
            h,
        );
        let view = NSView::initWithFrame(NSView::alloc(mtm), cg_rect(0, 0, w, h));
        let add = |pixmap: Pixmap, r| -> Result<()> {
            let image = NSImageView::initWithFrame(NSImageView::alloc(mtm), r);
            image.setImageScaling(NSImageScaling::ScaleAxesIndependently);
            let artwork = artwork(pixmap)?;
            image.setImage(Some(&artwork));
            view.addSubview(&image);
            Ok(())
        };
        add(
            art::edge(true, false, true),
            cg_rect(0, i32::from(h) - 14, w, 14),
        )?;
        add(art::edge(true, true, true), cg_rect(0, 0, w, 14))?;
        add(art::edge(false, false, true), cg_rect(0, 0, 14, h))?;
        add(
            art::edge(false, true, true),
            cg_rect(i32::from(w) - 14, 0, 14, h),
        )?;
        let width = art::BANNER_WIDTH;
        add(
            art::banner(),
            cg_rect(
                (i32::from(w) - i32::from(width)) / 2,
                i32::from(h) - 44,
                width,
                34,
            ),
        )?;
        Ok(Self::new(mtm, frame, &view))
    }
    fn id(&self) -> Result<u32> {
        ensure!(self.0.isVisible(), "Indicator panel is not visible");
        Ok(self.0.windowNumber().try_into()?)
    }
}
impl Drop for Panel {
    fn drop(&mut self) {
        self.0.close();
    }
}
fn artwork(pixels: Pixmap) -> Result<Retained<NSImage>> {
    let (w, h) = (pixels.width(), pixels.height());
    let canvas = bitmap(w as usize, h as usize, CGImageAlphaInfo::PremultipliedLast)?;
    let data = CGBitmapContextGetData(Some(&canvas));
    ensure!(!data.is_null(), "No indicator backing store");
    // Quartz and tiny-skia use premultiplied RGBA and the same width*4 stride.
    unsafe {
        std::ptr::copy_nonoverlapping(pixels.data().as_ptr(), data.cast(), pixels.data().len())
    };
    let cg = CGBitmapContextCreateImage(Some(&canvas)).context("Cannot draw indicator")?;
    Ok(NSImage::initWithCGImage_size(
        NSImage::alloc(),
        &cg,
        CGSize::new(w.into(), h.into()),
    ))
}

#[derive(Default)]
struct CursorMask(Option<u32>);
impl Drop for CursorMask {
    fn drop(&mut self) {
        if let Some(display) = self.0 {
            CGDisplayShowCursor(display);
        }
    }
}

pub fn overlay(cancelled: &AtomicBool) -> Result<()> {
    let request = read_message(&mut io::stdin().lock())?.context("Missing indicator request")?;
    match request {
        Indicator::Renew { lease } => control(&lease, b"renew"),
        Indicator::Dismiss { lease } => control(&lease, b"dismiss"),
        Indicator::Overlay {
            lease,
            monitors,
            preview,
            path,
        } => autoreleasepool(|_| {
            session()?;
            ensure!(!preview || !path.is_empty(), "Missing preview path");
            ensure!(
                CGPreflightListenEventAccess(),
                "Grant Input Monitoring permission to detect Esc"
            );
            let screens = layout(&monitors)?;
            let lease = Lease::create(lease_dir(&lease)?)?;
            let mtm = MainThreadMarker::new().context("AppKit requires the main thread")?;
            let app = NSApplication::sharedApplication(mtm);
            ensure!(
                app.setActivationPolicy(NSApplicationActivationPolicy::Accessory),
                "Cannot initialize accessory indicator"
            );
            app.finishLaunching();
            let primary = i32::from(
                screens
                    .iter()
                    .find(|s| s.primary)
                    .context("No primary display")?
                    .area
                    .height,
            );
            let initial = cursor()?;
            let mut panels = screens
                .iter()
                .map(|s| Panel::screen(mtm, s.area, primary))
                .collect::<Result<Vec<_>>>()?;
            let tip = i32::from(art::TIP);
            let pointer =
                NSImageView::initWithFrame(NSImageView::alloc(mtm), cg_rect(0, 0, 40, 40));
            let marker = Panel::new(
                mtm,
                cg_rect(
                    i32::from(initial.0) - tip,
                    primary - i32::from(initial.1) - tip,
                    40,
                    40,
                ),
                &pointer,
            );
            panels.push(marker);
            let mut hud = Hud {
                screens,
                panels,
                pointer,
                mask: CursorMask::default(),
            };
            let result = run(cancelled, &lease, &mut hud, initial, preview, &path);
            // Revoke first, even if a signal, lost display or broken pipe
            // interrupted the loop. Keep panels present until release finishes.
            let _ = fs::remove_file(lease.dir.join("hud"));
            input::emergency_release(&lease.dir);
            result
        }),
    }
}

struct Hud {
    screens: Vec<Monitor>,
    panels: Vec<Panel>,
    pointer: Retained<NSImageView>,
    mask: CursorMask,
}
fn run(
    cancelled: &AtomicBool,
    lease: &Lease,
    hud: &mut Hud,
    initial: (i16, i16),
    preview: bool,
    path: &[Frame],
) -> Result<()> {
    let Hud {
        screens,
        panels,
        pointer,
        mask,
    } = hud;
    let mut out = io::stdout().lock();
    let primary = screens
        .iter()
        .find(|s| s.primary)
        .context("No primary display")?;
    let marker = &panels.last().context("No pointer panel")?.0;
    let layers = Layers {
        pid: std::process::id() as i32,
        windows: panels.iter().map(Panel::id).collect::<Result<_>>()?,
    };
    layers.validate(screens.len())?;
    fs::write(lease.dir.join("layers"), serde_json::to_vec(&layers)?)?;
    let start = Instant::now();
    let mut expiry = start + if preview { PREVIEW } else { LIFETIME };
    let mut pulse = start;
    let mut ready = false;
    let mut last = None;
    let mut following = false;
    let mut follower = Follower::new(initial, now());
    while !cancelled.load(Ordering::Relaxed) && lease.active(&mut expiry, preview)? {
        if CGEventSource::key_state(CGEventSourceStateID::HIDSystemState, 53) {
            fs::remove_file(lease.dir.join("hud"))?;
            writeln!(out, "PI-HUD-ESC")?;
            out.flush()?;
            break;
        }
        autoreleasepool(|_| -> Result<()> {
            let real = cursor()?;
            if !following && (!preview || real != initial) {
                following = true;
                if CGDisplayHideCursor(primary.display) == CGError::Success {
                    mask.0 = Some(primary.display);
                }
            }
            let frame = if following {
                follower.follow(real, now(), || mask.0.and_then(|_| lease.jump()))
            } else {
                path[(start.elapsed().as_secs_f64() * 60.) as usize % path.len()]
            };
            let halo = following && mask.0.is_none();
            let near = !following && frame.x.abs_diff(real.0) < 12 && frame.y.abs_diff(real.1) < 12;
            if last != Some((frame, halo, near)) {
                let tip = f64::from(art::TIP);
                marker.setFrameOrigin(CGPoint::new(
                    f64::from(frame.x) - tip,
                    f64::from(primary.area.height) - f64::from(frame.y) - tip,
                ));
                let image = artwork(if halo {
                    art::halo(frame.angle)
                } else {
                    art::arrow(frame.angle)
                })?;
                pointer.setImage(Some(&image));
                pointer.setHidden(near);
                marker.displayIfNeeded();
                last = Some((frame, halo, near));
            }
            NSRunLoop::currentRunLoop()
                .runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(TICK.as_secs_f64()));
            if Instant::now() >= pulse {
                session()?;
                ensure!(
                    CGPreflightListenEventAccess() && monitors()? == *screens,
                    "Desktop changed or Esc unavailable"
                );
                for (panel, &id) in panels.iter().zip(&layers.windows) {
                    ensure!(panel.id()? == id, "Indicator window changed");
                }
                writeln!(out, "{}", if ready { "." } else { "PI-HUD-READY" })?;
                out.flush()?;
                ready = true;
                pulse = Instant::now() + PULSE;
            }
            Ok(())
        })?;
    }
    Ok(())
}
