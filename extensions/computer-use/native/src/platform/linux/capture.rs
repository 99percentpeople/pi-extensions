use super::{Desktop, Rect};
use crate::protocol::MAX_REPLY;
use anyhow::{Context, Result, ensure};
use std::{fs, path::Path};
use x11rb::{
    connection::Connection,
    image::{Image, PixelLayout},
    protocol::{
        composite,
        render::{self, Color, PictOp},
        shape, xfixes,
        xproto::{self as x, AtomEnum, MapState, Rectangle, WindowClass},
    },
};

impl Desktop<'_> {
    pub(super) fn capture(&self, area: Rect) -> Result<Vec<u8>> {
        let Rect {
            x,
            y,
            width,
            height,
        } = area;
        let screen = &self.conn.setup().roots[self.screen];
        ensure!(
            width > 0 && height > 0 && u32::from(width) * u32::from(height) <= 25_000_000,
            "Use a smaller region (25 MP maximum)"
        );
        ensure!(
            x >= 0
                && y >= 0
                && x as u32 + width as u32 <= screen.width_in_pixels as u32
                && y as u32 + height as u32 <= screen.height_in_pixels as u32,
            "Region outside X11 screen"
        );
        let (image, _) = if let Some(dir) = &self.lease {
            let pixmap = self
                .layers(dir, area)
                .context("Cannot exclude the X11 control indicator")?;
            Image::get(&self.conn, pixmap, 0, 0, width, height)?
        } else {
            Image::get(&self.conn, self.root, x, y, width, height)?
        };
        self.live()?;
        let layout = self.layout()?;
        let mut rgb = Vec::with_capacity(width as usize * height as usize * 3);
        for y in 0..height {
            if y % 128 == 0 {
                self.live()?;
            }
            for x in 0..width {
                let (r, g, b) = layout.decode(image.get_pixel(x, y));
                rgb.extend_from_slice(&[(r >> 8) as u8, (g >> 8) as u8, (b >> 8) as u8]);
            }
        }
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, width.into(), height.into());
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&rgb)?;
        writer.finish()?;
        ensure!(
            bytes.len() <= MAX_REPLY,
            "Desktop result exceeds 32 MiB. Use a smaller region."
        );
        self.live()?;
        Ok(bytes)
    }

    fn layout(&self) -> Result<PixelLayout> {
        let screen = &self.conn.setup().roots[self.screen];
        let visual = screen
            .allowed_depths
            .iter()
            .flat_map(|d| &d.visuals)
            .find(|v| v.visual_id == screen.root_visual)
            .context("Unknown X11 visual")?;
        Ok(PixelLayout::from_visual_type(*visual)?)
    }

    // Composite retains the underlying mapped windows even without a compositor.
    // Use Render on a scratch pixmap; never unmap the HUD, even briefly. All
    // server-side resources belong to this request's short-lived connection.
    fn layers(&self, dir: &Path, area: Rect) -> Result<u32> {
        let excluded: Vec<u32> = serde_json::from_slice(&fs::read(dir.join("layers"))?)?;
        ensure!(!excluded.is_empty(), "Missing indicator layers");
        let c = &self.conn;
        let screen = &c.setup().roots[self.screen];
        composite::query_version(c, 0, 4)?.reply()?;
        xfixes::query_version(c, 4, 0)?.reply()?;
        let formats = render::query_pict_formats(c)?.reply()?;
        let picture = |drawable, visual| -> Result<u32> {
            let format = formats.screens[self.screen]
                .depths
                .iter()
                .flat_map(|d| &d.visuals)
                .find(|v| v.visual == visual)
                .context("Missing Render format")?
                .format;
            let id = c.generate_id()?;
            render::create_picture(c, id, drawable, format, &Default::default())?.check()?;
            Ok(id)
        };
        let Rect {
            x,
            y,
            width,
            height,
        } = area;
        let pixmap = c.generate_id()?;
        x::create_pixmap(c, screen.root_depth, pixmap, self.root, width, height)?.check()?;
        let dst = picture(pixmap, screen.root_visual)?;
        let bare = c.generate_id()?;
        let occupied = c.generate_id()?;
        xfixes::create_region(
            c,
            bare,
            &[Rectangle {
                x: 0,
                y: 0,
                width: screen.width_in_pixels,
                height: screen.height_in_pixels,
            }],
        )?
        .check()?;
        xfixes::create_region(c, occupied, &[])?.check()?;
        let mut stack = vec![];
        for id in x::query_tree(c, self.root)?.reply()?.children {
            let Ok(attr) = x::get_window_attributes(c, id)?.reply() else {
                continue;
            };
            if attr.map_state != MapState::VIEWABLE || attr.class != WindowClass::INPUT_OUTPUT {
                continue;
            }
            let Ok(g) = x::get_geometry(c, id)?.reply() else {
                continue;
            };
            let rect = Rectangle {
                x: g.x,
                y: g.y,
                width: g.width.saturating_add(g.border_width.saturating_mul(2)),
                height: g.height.saturating_add(g.border_width.saturating_mul(2)),
            };
            xfixes::set_region(c, occupied, &[rect])?.check()?;
            xfixes::subtract_region(c, bare, occupied, bare)?.check()?;
            if !excluded.contains(&id) {
                stack.push((id, attr.visual, rect, g.border_width));
            }
        }
        // Prefer the desktop manager's root pixmap. Otherwise sample a bare
        // point for solid backgrounds, or use black if entirely covered.
        let bg = self.property(self.root, self.atom(b"_XROOTPMAP_ID")?, AtomEnum::PIXMAP, 1)?;
        if let Some(&wallpaper) = bg.first() {
            let src = picture(wallpaper, screen.root_visual)?;
            render::composite(
                c,
                PictOp::SRC,
                src,
                0u32,
                dst,
                x,
                y,
                0,
                0,
                0,
                0,
                width,
                height,
            )?
            .check()?;
        } else {
            let mut color = Color {
                alpha: u16::MAX,
                ..Default::default()
            };
            if let Some(r) = xfixes::fetch_region(c, bare)?
                .reply()?
                .rectangles
                .iter()
                .max_by_key(|r| r.width as u32 * r.height as u32)
            {
                let (sample, _) = Image::get(
                    c,
                    self.root,
                    r.x + (r.width / 2) as i16,
                    r.y + (r.height / 2) as i16,
                    1,
                    1,
                )?;
                (color.red, color.green, color.blue) =
                    self.layout()?.decode(sample.get_pixel(0, 0));
            }
            render::fill_rectangles(
                c,
                PictOp::SRC,
                dst,
                color,
                &[Rectangle {
                    x: 0,
                    y: 0,
                    width,
                    height,
                }],
            )?
            .check()?;
        }
        let opacity = self.atom(b"_NET_WM_WINDOW_OPACITY")?;
        for (id, visual, r, border) in stack {
            self.live()?;
            let left = r.x as i32 - x as i32;
            let top = r.y as i32 - y as i32;
            if left >= width as i32
                || top >= height as i32
                || left + r.width as i32 <= 0
                || top + r.height as i32 <= 0
            {
                continue;
            }
            let alpha = self
                .property(id, opacity, AtomEnum::CARDINAL, 1)?
                .first()
                .copied()
                .unwrap_or(u32::MAX);
            if alpha == 0 {
                continue;
            }
            let mask = if alpha == u32::MAX {
                0
            } else {
                let mask = c.generate_id()?;
                render::create_solid_fill(
                    c,
                    mask,
                    Color {
                        alpha: (alpha >> 16) as u16,
                        ..Default::default()
                    },
                )?
                .check()?;
                mask
            };
            let layer = c.generate_id()?;
            composite::name_window_pixmap(c, id, layer)?.check()?;
            let src = picture(layer, visual)?;
            let shape = shape::get_rectangles(c, id, shape::SK::BOUNDING)?.reply()?;
            render::set_picture_clip_rectangles(
                c,
                dst,
                (left + border as i32).try_into()?,
                (top + border as i32).try_into()?,
                &shape.rectangles,
            )?
            .check()?;
            render::composite(
                c,
                PictOp::OVER,
                src,
                mask,
                dst,
                0,
                0,
                0,
                0,
                left.try_into()?,
                top.try_into()?,
                r.width,
                r.height,
            )?
            .check()?;
        }
        Ok(pixmap)
    }
}
