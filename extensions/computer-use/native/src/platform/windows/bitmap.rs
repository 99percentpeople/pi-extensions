//! Top-down, 32-bit GDI surfaces for both screen reads and layered HUD windows.
use super::{Desktop, Rect};
use anyhow::{Result, ensure};
use std::{ptr::null_mut, sync::atomic::Ordering::SeqCst};
use windows_sys::Win32::{Graphics::Gdi::*, UI::WindowsAndMessaging::*};

pub(super) struct Surface {
    pub dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    len: usize,
}
impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            if !self.old.is_null() {
                SelectObject(self.dc, self.old);
            }
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
            DeleteDC(self.dc);
        }
    }
}
impl Surface {
    pub fn new(width: u32, height: u32) -> Result<Self> {
        ensure!(
            width > 0 && height > 0 && u64::from(width) * u64::from(height) <= 25_000_000,
            "Invalid bitmap size"
        );
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = null_mut();
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            ensure!(!dc.is_null(), "Cannot create desktop surface");
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            let mut surface = Self {
                dc,
                bitmap,
                old: null_mut(),
                bits: bits.cast(),
                len: (width * height * 4) as usize,
            };
            ensure!(
                !bitmap.is_null() && !bits.is_null(),
                "Cannot create DIB section"
            );
            surface.old = SelectObject(dc, bitmap);
            ensure!(!surface.old.is_null(), "Cannot select desktop bitmap");
            Ok(surface)
        }
    }
    pub fn bytes(&mut self) -> Result<&mut [u8]> {
        // GDI may batch draws. Synchronize before CPU access; 32-bit rows have
        // no padding, and the slice is borrowed only until the next DC operation.
        ensure!(
            unsafe { GdiFlush() } != 0,
            "Cannot synchronize desktop surface"
        );
        Ok(unsafe { std::slice::from_raw_parts_mut(self.bits, self.len) })
    }
}

pub(super) fn check_area(area: Rect) -> Result<()> {
    let (w, h) = (i32::from(area.width), i32::from(area.height));
    ensure!(
        w > 0 && h > 0 && u32::from(area.width) * u32::from(area.height) <= 25_000_000,
        "Use a smaller region (25 MP maximum)"
    );
    let (x, y) = (i32::from(area.x), i32::from(area.y));
    unsafe {
        let left = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let top = GetSystemMetrics(SM_YVIRTUALSCREEN);
        ensure!(
            x >= left
                && y >= top
                && x + w <= left + GetSystemMetrics(SM_CXVIRTUALSCREEN)
                && y + h <= top + GetSystemMetrics(SM_CYVIRTUALSCREEN),
            "Region outside virtual screen"
        );
    }
    Ok(())
}
impl Desktop {
    pub(super) fn capture(&self, area: Rect, bytes: Vec<u8>) -> Result<Vec<u8>> {
        check_area(area)?;
        let (w, h) = (area.width.into(), area.height.into());
        let mut surface = Surface::new(w, h)?;
        self.live()?;
        ensure!(
            self.lease
                .as_ref()
                .is_none_or(|s| s.capture.load(SeqCst) == 1),
            "Windows cannot exclude the control indicator from capture. Check desktop composition and Windows 10 version 2004 or later."
        );
        unsafe {
            let source = GetDC(null_mut());
            ensure!(!source.is_null(), "Cannot access desktop pixels");
            let ok = BitBlt(
                surface.dc,
                0,
                0,
                w as i32,
                h as i32,
                source,
                area.x.into(),
                area.y.into(),
                SRCCOPY,
            );
            ReleaseDC(null_mut(), source);
            ensure!(ok != 0, "Desktop capture failed");
        }
        self.live()?;
        let result = encode(&mut surface, w, h, bytes)?;
        self.live()?;
        Ok(result)
    }
}

fn encode(surface: &mut Surface, w: u32, h: u32, mut bytes: Vec<u8>) -> Result<Vec<u8>> {
    let pixels = surface.bytes()?;
    // BGRX -> RGB in place. The fourth byte is not a valid alpha channel.
    for i in 0..pixels.len() / 4 {
        let (b, g, r) = (pixels[4 * i], pixels[4 * i + 1], pixels[4 * i + 2]);
        pixels[3 * i..3 * i + 3].copy_from_slice(&[r, g, b]);
    }
    let mut encoder = png::Encoder::new(&mut bytes, w, h);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&pixels[..(w * h * 3) as usize])?;
    writer.finish()?;
    Ok(bytes)
}

#[cfg(test)]
#[test]
fn offscreen_capture_ignores_alpha_and_preserves_inline_prefix() -> Result<()> {
    let mut surface = Surface::new(3, 1)?;
    for prefix in [b"".as_slice(), b"{}\n".as_slice()] {
        surface
            .bytes()?
            .copy_from_slice(&[3, 2, 1, 0, 6, 5, 4, 128, 9, 8, 7, 255]);
        let bytes = encode(&mut surface, 3, 1, prefix.to_vec())?;
        let data = bytes.strip_prefix(prefix).unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(data)).read_info()?;
        let mut rgb = [0; 9];
        assert_eq!(reader.next_frame(&mut rgb)?.color_type, png::ColorType::Rgb);
        assert_eq!(rgb, [1, 2, 3, 4, 5, 6, 7, 8, 9]);
    }
    Ok(())
}
