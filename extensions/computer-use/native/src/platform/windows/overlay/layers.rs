use super::super::{Monitor, bitmap::Surface};
use crate::hud::{Frame, art};
use anyhow::{Result, ensure};
use std::ptr::{null, null_mut};
use tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};
use windows_sys::{
    Wdk::System::SystemServices::RtlGetVersion,
    Win32::{
        Foundation::{HWND, POINT, SIZE},
        Graphics::{Dwm::DwmFlush, Gdi::*},
        System::SystemInformation::OSVERSIONINFOW,
        UI::WindowsAndMessaging::*,
    },
    core::w,
};

// Query every layer only after the compositor has applied the affinity. A
// successful setter alone does not mean the next capture is safe.
fn capture_ready(flush: i32, mut affinities: impl Iterator<Item = u32>) -> bool {
    flush == 0
        && affinities.next() == Some(WDA_EXCLUDEFROMCAPTURE)
        && affinities.all(|a| a == WDA_EXCLUDEFROMCAPTURE)
}

#[cfg(test)]
#[test]
fn reject_uncomposed_blackout_or_missing_layers() {
    let ready = |status, values: &[u32]| capture_ready(status, values.iter().copied());
    assert!(ready(0, &[0x11, 0x11]));
    assert!(!ready(-1, &[0x11]));
    assert!(!ready(0, &[]));
    assert!(!ready(0, &[1]));
    assert!(!ready(0, &[0x11, 0]));
}

struct Layer(HWND);
impl Drop for Layer {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.0);
        }
    }
}
impl Layer {
    fn new() -> Result<Self> {
        // A layered, transparent top-level window passes pointer events to the
        // desktop below. It is unnamed, cannot activate and has no taskbar item.
        let style =
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
        let h = unsafe {
            CreateWindowExW(
                style,
                w!("STATIC"),
                null(),
                WS_POPUP,
                0,
                0,
                1,
                1,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            )
        };
        ensure!(!h.is_null(), "Cannot create indicator window");
        let layer = Self(h);
        ensure!(
            unsafe { GetWindowLongW(h, GWL_EXSTYLE) } as u32 & style == style,
            "Cannot make indicator non-interactive"
        );
        Ok(layer)
    }
    fn exclude(&self) -> bool {
        unsafe { SetWindowDisplayAffinity(self.0, WDA_EXCLUDEFROMCAPTURE) != 0 }
    }
    fn affinity(&self) -> u32 {
        let mut affinity = 0;
        if unsafe { GetWindowDisplayAffinity(self.0, &mut affinity) } == 0 {
            return 0;
        }
        affinity
    }
    fn draw(&self, x: i32, y: i32, w: u32, h: u32, src: Pixmap) -> Result<()> {
        let mut surface = Surface::new(w, h)?;
        let scaled;
        let pixels = if (w, h) == (src.width(), src.height()) {
            src.data()
        } else {
            let mut image =
                Pixmap::new(w, h).ok_or_else(|| anyhow::anyhow!("Invalid indicator size"))?;
            let paint = PixmapPaint {
                quality: FilterQuality::Bilinear,
                ..Default::default()
            };
            image.draw_pixmap(
                0,
                0,
                src.as_ref(),
                &paint,
                Transform::from_scale(
                    w as f32 / src.width() as f32,
                    h as f32 / src.height() as f32,
                ),
                None,
            );
            scaled = image;
            scaled.data()
        };
        // tiny-skia and UpdateLayeredWindow both use premultiplied alpha.
        for (dst, p) in surface
            .bytes()?
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(pixels.as_chunks::<4>().0)
        {
            dst.copy_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
        let size = SIZE {
            cx: w as i32,
            cy: h as i32,
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            ensure!(
                UpdateLayeredWindow(
                    self.0,
                    null_mut(),
                    &POINT { x, y },
                    &size,
                    surface.dc,
                    &POINT::default(),
                    0,
                    &blend,
                    ULW_ALPHA
                ) != 0,
                "Cannot render indicator"
            );
            ensure!(
                SetWindowPos(
                    self.0,
                    HWND_TOPMOST,
                    x,
                    y,
                    size.cx,
                    size.cy,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW
                ) != 0,
                "Cannot position indicator"
            );
        }
        Ok(())
    }
}

pub(super) struct Layers {
    frames: Vec<Layer>,
    arrow: Layer,
    last: Option<(Frame, u32)>,
}
impl Layers {
    pub fn new(monitors: &[Monitor]) -> Result<Self> {
        let mut frames = vec![];
        for m in monitors {
            let (x, y) = (i32::from(m.area.x), i32::from(m.area.y));
            let (w, h) = (u32::from(m.area.width), u32::from(m.area.height));
            let scaled = |n: f32| (n * m.scale).round() as u32;
            let edge = scaled(14.);
            let banner = scaled(art::BANNER_WIDTH as f32);
            // Narrow strips avoid allocating a full transparent desktop bitmap.
            for (dx, dy, width, height, src) in [
                (0, 0, w, edge, art::edge(true, false, true)),
                (
                    0,
                    h as i32 - edge as i32,
                    w,
                    edge,
                    art::edge(true, true, true),
                ),
                (0, 0, edge, h, art::edge(false, false, true)),
                (
                    w as i32 - edge as i32,
                    0,
                    edge,
                    h,
                    art::edge(false, true, true),
                ),
                (
                    (w as i32 - banner as i32) / 2,
                    scaled(10.) as i32,
                    banner,
                    scaled(34.),
                    art::banner(),
                ),
            ] {
                let layer = Layer::new()?;
                layer.draw(x + dx, y + dy, width, height, src)?;
                frames.push(layer);
            }
        }
        Ok(Self {
            frames,
            arrow: Layer::new()?,
            last: None,
        })
    }
    pub fn exclude(&self) -> bool {
        // Older builds may accept 0x11 but interpret it as WDA_MONITOR, which
        // blacks out the covered pixels instead of returning the desktop.
        let mut info = OSVERSIONINFOW {
            dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
            ..Default::default()
        };
        let layers = || self.frames.iter().chain([&self.arrow]);
        (unsafe { RtlGetVersion(&mut info) >= 0 })
            && info.dwBuildNumber >= 19041
            && layers().all(Layer::exclude)
            && capture_ready(unsafe { DwmFlush() }, layers().map(Layer::affinity))
    }
    pub fn update(&mut self, frame: Frame, scale: f32, visible: bool) -> Result<()> {
        if !visible {
            if self.last.take().is_some() {
                unsafe {
                    ShowWindow(self.arrow.0, SW_HIDE);
                }
            }
            return Ok(());
        }
        let tip = (art::TIP as f32 * scale).round() as u32;
        let x = i32::from(frame.x) - tip as i32;
        let y = i32::from(frame.y) - tip as i32;
        if let Some((last, old_tip)) = self.last
            && old_tip == tip
            && last.angle == frame.angle
        {
            if last != frame {
                ensure!(
                    unsafe {
                        SetWindowPos(
                            self.arrow.0,
                            HWND_TOPMOST,
                            x,
                            y,
                            0,
                            0,
                            SWP_NOACTIVATE | SWP_NOSIZE,
                        )
                    } != 0,
                    "Cannot move indicator"
                );
            }
        } else {
            self.arrow
                .draw(x, y, tip * 2, tip * 2, art::arrow(frame.angle))?;
        }
        self.last = Some((frame, tip));
        Ok(())
    }
    pub fn intact(&self) -> bool {
        self.frames
            .iter()
            .chain([&self.arrow])
            .all(|l| unsafe { IsWindow(l.0) != 0 })
    }
}
