use super::Desktop;
use crate::{
    hud::{
        Frame,
        art::{self, BANNER_WIDTH, TIP},
    },
    protocol::Rect,
};
use anyhow::{Context, Result, ensure};
use tiny_skia::Pixmap;
use x11rb::{
    connection::Connection,
    image::{Image, PixelLayout},
    protocol::{
        composite, shape, xfixes,
        xproto::{self as x, AtomEnum, Rectangle},
    },
    wrapper::ConnectionExt,
};

struct Layer {
    window: u32,
    pixmap: u32,
}

pub(super) struct Layers<'a> {
    d: &'a Desktop<'a>,
    visual: x::Visualtype,
    depth: u8,
    alpha: bool,
    colormap: u32,
    gc: u32,
    windows: Vec<u32>,
    cursor: Option<(Layer, Frame)>,
    hidden: bool,
}

impl<'a> Layers<'a> {
    pub fn new(d: &'a Desktop<'a>, preview: bool) -> Result<Self> {
        let c = &d.conn;
        let screen = &c.setup().roots[d.screen];
        let version = shape::query_version(c)?
            .reply()
            .context("The indicator requires X Shape")?;
        ensure!(
            (version.major_version, version.minor_version) >= (1, 1),
            "X Shape input masks unavailable"
        );
        ensure!(
            xfixes::query_version(c, 4, 0)?.reply()?.major_version >= 4,
            "The indicator requires XFixes 4 or later"
        );
        let atom = d.atom(format!("_NET_WM_CM_S{}", d.screen).as_bytes())?;
        let composited = atom != 0 && x::get_selection_owner(c, atom)?.reply()?.owner != 0;
        if !preview {
            let v = composite::query_version(c, 0, 4)?
                .reply()
                .context("The indicator requires XComposite")?;
            ensure!(
                (v.major_version, v.minor_version) >= (0, 2),
                "The indicator requires XComposite 0.2 or later"
            );
            if !composited {
                // Retain window pixmaps beneath the HUD for capture.rs.
                composite::redirect_subwindows(c, d.root, composite::Redirect::AUTOMATIC)?
                    .check()?;
            }
        }
        let argb = screen
            .allowed_depths
            .iter()
            .filter(|dep| dep.depth == 32)
            .flat_map(|dep| &dep.visuals)
            .find(|v| {
                composited
                    && v.class == x::VisualClass::TRUE_COLOR
                    && (v.red_mask | v.green_mask | v.blue_mask) == 0xffffff
            });
        let alpha = argb.is_some();
        let visual = *argb
            .or_else(|| {
                screen
                    .allowed_depths
                    .iter()
                    .flat_map(|dep| &dep.visuals)
                    .find(|v| v.visual_id == screen.root_visual)
            })
            .context("No X11 visual for the indicator")?;
        let depth = if alpha { 32 } else { screen.root_depth };
        let colormap = c.generate_id()?;
        x::create_colormap(
            c,
            x::ColormapAlloc::NONE,
            colormap,
            d.root,
            visual.visual_id,
        )?
        .check()?;
        let gc = c.generate_id()?;
        let scratch = c.generate_id()?;
        x::create_pixmap(c, depth, scratch, d.root, 1, 1)?.check()?;
        x::create_gc(c, gc, scratch, &Default::default())?.check()?;
        x::free_pixmap(c, scratch)?.check()?;
        Ok(Self {
            d,
            visual,
            depth,
            alpha,
            colormap,
            gc,
            windows: vec![],
            cursor: None,
            hidden: false,
        })
    }

    pub fn ids(&self) -> &[u32] {
        &self.windows
    }

    pub fn monitor(&mut self, m: Rect) -> Result<()> {
        let n = if self.alpha { 14 } else { 1 };
        let Rect {
            x,
            y,
            width: w,
            height: h,
        } = m;
        ensure!(
            w >= BANNER_WIDTH && h >= 44,
            "Monitor too small for the control indicator"
        );
        for reverse in [false, true] {
            let left = if reverse {
                (x as i32 + (w - n) as i32).try_into()?
            } else {
                x
            };
            let top = if reverse {
                (y as i32 + (h - n) as i32).try_into()?
            } else {
                y
            };
            self.popup(x, top, w, n, &art::edge(true, reverse, self.alpha), false)?;
            self.popup(left, y, n, h, &art::edge(false, reverse, self.alpha), false)?;
        }
        self.popup(
            x + ((w - BANNER_WIDTH) / 2) as i16,
            y + 10,
            BANNER_WIDTH,
            34,
            &art::banner(),
            true,
        )?;
        Ok(())
    }

    fn popup(
        &mut self,
        x: i16,
        y: i16,
        w: u16,
        h: u16,
        tile: &Pixmap,
        shaped: bool,
    ) -> Result<Layer> {
        let c = &self.d.conn;
        let window = c.generate_id()?;
        let pixmap = c.generate_id()?;
        x::create_pixmap(
            c,
            self.depth,
            pixmap,
            self.d.root,
            tile.width() as u16,
            tile.height() as u16,
        )?
        .check()?;
        // The backing tile also handles Expose without a repaint callback.
        let attrs = x::CreateWindowAux::new()
            .override_redirect(1)
            .border_pixel(0)
            .colormap(self.colormap);
        x::create_window(
            c,
            self.depth,
            window,
            self.d.root,
            x,
            y,
            w,
            h,
            0,
            x::WindowClass::INPUT_OUTPUT,
            self.visual.visual_id,
            &attrs,
        )?
        .check()?;
        c.change_property8(
            x::PropMode::REPLACE,
            window,
            AtomEnum::WM_NAME,
            AtomEnum::STRING,
            b"Pi Computer Use HUD",
        )?
        .check()?;
        // No focus or input grabs. Install the empty hit-test mask BEFORE map.
        shape::rectangles(
            c,
            shape::SO::SET,
            shape::SK::INPUT,
            x::ClipOrdering::UNSORTED,
            window,
            0,
            0,
            &[],
        )?
        .check()?;
        let layer = Layer { window, pixmap };
        self.paint(&layer, tile, shaped)?;
        x::map_window(c, window)?.check()?;
        self.windows.push(window);
        Ok(layer)
    }

    fn paint(&self, layer: &Layer, tile: &Pixmap, shaped: bool) -> Result<()> {
        let c = &self.d.conn;
        let (w, h) = (tile.width() as u16, tile.height() as u16);
        let mut image = Image::allocate_native(w, h, self.depth, c.setup())?;
        let layout = PixelLayout::from_visual_type(self.visual)?;
        let mut mask = vec![];
        for y in 0..h {
            let mut start = None;
            for x in 0..w {
                let px = tile.pixels()[y as usize * w as usize + x as usize];
                let rgb = if self.alpha {
                    (px.red(), px.green(), px.blue())
                } else {
                    let color = px.demultiply();
                    (color.red(), color.green(), color.blue())
                };
                let pixel =
                    layout.encode((rgb.0 as u16 * 257, rgb.1 as u16 * 257, rgb.2 as u16 * 257));
                image.put_pixel(
                    x,
                    y,
                    if self.alpha {
                        pixel | ((px.alpha() as u32) << 24)
                    } else {
                        pixel
                    },
                );
                // Without an ARGB compositor use scanline runs for the rounded
                // banner and rotating cursor, not their opaque bounding boxes.
                if !self.alpha && shaped {
                    if px.alpha() >= 120 {
                        start.get_or_insert(x);
                    }
                    if (px.alpha() < 120 || x == w - 1)
                        && let Some(left) = start.take()
                    {
                        mask.push(Rectangle {
                            x: left as i16,
                            y: y as i16,
                            width: x - left + u16::from(px.alpha() >= 120),
                            height: 1,
                        });
                    }
                }
            }
        }
        for cookie in image.put(c, layer.pixmap, self.gc, 0, 0)? {
            cookie.check()?;
        }
        // Servers may snapshot the background instead of retaining a live
        // reference. Rebind it after each rotation before clearing the window.
        let background = x::ChangeWindowAttributesAux::new().background_pixmap(layer.pixmap);
        x::change_window_attributes(c, layer.window, &background)?.check()?;
        if !self.alpha && shaped {
            shape::rectangles(
                c,
                shape::SO::SET,
                shape::SK::BOUNDING,
                x::ClipOrdering::UNSORTED,
                layer.window,
                0,
                0,
                &mask,
            )?
            .check()?;
        }
        Ok(())
    }

    pub fn position(&mut self, frame: Frame, follow: bool) -> Result<()> {
        let (x, y) = (frame.x.saturating_sub(TIP), frame.y.saturating_sub(TIP));
        let c = &self.d.conn;
        if let Some((layer, prev)) = &self.cursor {
            if prev.angle != frame.angle {
                self.paint(layer, &art::arrow(frame.angle), true)?;
                x::clear_area(c, false, layer.window, 0, 0, 0, 0)?.check()?;
            }
            if prev.x != frame.x || prev.y != frame.y {
                let change = x::ConfigureWindowAux::new().x(x as i32).y(y as i32);
                x::configure_window(c, layer.window, &change)?.check()?;
            }
            self.cursor.as_mut().unwrap().1 = frame;
        } else {
            let layer = self.popup(x, y, 40, 40, &art::arrow(frame.angle), true)?;
            self.cursor = Some((layer, frame));
        }
        if follow && !self.hidden {
            xfixes::hide_cursor(c, self.d.root)?.check()?;
            self.hidden = true;
        }
        Ok(())
    }

    pub fn keep_above(&self) -> Result<()> {
        let c = &self.d.conn;
        let stack = x::query_tree(c, self.d.root)?.reply()?.children;
        if !stack.ends_with(&self.windows) {
            let raise = x::ConfigureWindowAux::new().stack_mode(x::StackMode::ABOVE);
            for &window in &self.windows {
                x::configure_window(c, window, &raise)?.check()?;
            }
        }
        Ok(())
    }
}

impl Drop for Layers<'_> {
    fn drop(&mut self) {
        if self.hidden
            && let Ok(cookie) = xfixes::show_cursor(&self.d.conn, self.d.root)
        {
            let _ = cookie.check();
        }
        // The connection owns all windows, pixmaps and Composite redirection.
    }
}
