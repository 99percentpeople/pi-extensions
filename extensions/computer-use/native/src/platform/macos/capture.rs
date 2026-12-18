//! ScreenCaptureKit never hides the indicator to take a screenshot. All SC
//! objects stay in their callback; only retained, immutable CGImages cross it.
use super::{Desktop, Window, cg_rect, check_window, monitors, session};
use crate::{
    protocol::{MAX_REPLY, Rect},
    quartz::{Layers, Tile, tile},
};
use anyhow::{Context, Result, bail, ensure};
use block2::RcBlock;
use objc2::{AnyThread, rc::autoreleasepool};
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::*;
use objc2_foundation::{NSArray, NSDate, NSError, NSRunLoop};
use objc2_screen_capture_kit::{
    SCContentFilter, SCScreenshotManager, SCShareableContent, SCStreamConfiguration,
};
use std::{
    fs,
    ptr::{self, NonNull},
    sync::mpsc::{self, Sender},
    time::{Duration, Instant},
};

type Reply = Result<(Tile, CFRetained<CGImage>)>;

fn request(
    content: &SCShareableContent,
    tiles: &[Tile],
    layers: Option<&Layers>,
    send: &Sender<Reply>,
) -> Result<()> {
    // The callback grants access to content for its duration. All Objective-C
    // arguments are retained by the framework for each asynchronous request.
    unsafe {
        let mut excluded = Vec::new();
        if let Some(hud) = layers {
            let windows = content.windows();
            for &id in &hud.windows {
                let found = windows
                    .iter()
                    .find(|w| {
                        w.windowID() == id
                            && w.owningApplication()
                                .is_some_and(|app| app.processID() == hud.pid)
                    })
                    .context("Cannot identify the control indicator windows")?;
                excluded.push(found);
            }
        }
        let excluded = NSArray::from_retained_slice(&excluded);
        let displays = content.displays();
        for &part in tiles {
            let display = displays
                .iter()
                .find(|m| m.displayID() == part.display)
                .context("Display changed during capture")?;
            let filter = SCContentFilter::initWithDisplay_excludingWindows(
                SCContentFilter::alloc(),
                &display,
                &excluded,
            );
            let config = SCStreamConfiguration::new();
            config.setShowsCursor(false);
            config.setSourceRect(cg_rect(
                part.source.0,
                part.source.1,
                part.width,
                part.height,
            ));
            config.setWidth(part.width.into());
            config.setHeight(part.height.into());
            let send = send.clone();
            let callback = RcBlock::new(move |image: *mut CGImage, error: *mut NSError| {
                let result = NonNull::new(image)
                    .filter(|_| error.is_null())
                    .map(|p| (part, CFRetained::retain(p)))
                    .context("ScreenCaptureKit capture failed");
                let _ = send.send(result);
            });
            SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
                &filter,
                &config,
                Some(&callback),
            );
        }
    }
    Ok(())
}

pub(super) fn bitmap(w: usize, h: usize, alpha: CGImageAlphaInfo) -> Result<CFRetained<CGContext>> {
    let rgb = CGColorSpace::new_device_rgb().context("No RGB color space")?;
    // A null buffer requests owned Quartz storage. Explicit RGBA stride is
    // shared with tiny-skia; no pointer into a temporary Rust allocation escapes.
    unsafe { CGBitmapContextCreate(ptr::null_mut(), w, h, 8, w * 4, Some(&rgb), alpha.0) }
        .context("Cannot allocate Quartz bitmap")
}
fn png(canvas: &CGContext, area: Rect) -> Result<Vec<u8>> {
    let ptr = CGBitmapContextGetData(Some(canvas));
    let w = usize::from(area.width);
    ensure!(
        !ptr.is_null()
            && CGBitmapContextGetBytesPerRow(Some(canvas)) == w * 4
            && CGBitmapContextGetHeight(Some(canvas)) == usize::from(area.height),
        "Invalid Quartz pixels"
    );
    // The context owns w*height*4 bytes and is not drawn to during encoding.
    let pixels =
        unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), w * usize::from(area.height) * 4) };
    let mut output = Vec::new();
    let mut encoder = png::Encoder::new(&mut output, area.width.into(), area.height.into());
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header()?;
    let mut stream = writer.stream_writer()?;
    let mut row = vec![0; w * 3];
    for src in pixels.chunks_exact(w * 4) {
        for (rgba, rgb) in src
            .as_chunks::<4>()
            .0
            .iter()
            .zip(row.as_chunks_mut::<3>().0)
        {
            rgb.copy_from_slice(&rgba[..3]);
        }
        std::io::Write::write_all(&mut stream, &row)?;
    }
    stream.finish()?;
    writer.finish()?;
    ensure!(
        output.len() <= MAX_REPLY,
        "Desktop result exceeds 32 MiB. Use a smaller region."
    );
    Ok(output)
}

pub(super) fn capture(d: &Desktop, area: Rect, guard: Option<&Window>) -> Result<Vec<u8>> {
    ensure!(
        CGPreflightScreenCaptureAccess(),
        "Screen Recording permission required"
    );
    ensure!(
        area.width > 0
            && area.height > 0
            && u32::from(area.width) * u32::from(area.height) <= 25_000_000,
        "Invalid capture area"
    );
    let screens = monitors()?;
    let layers = d
        .lease
        .as_ref()
        .map(|dir| -> Result<Layers> {
            let layers: Layers = serde_json::from_slice(&fs::read(dir.join("layers"))?)?;
            layers.validate(screens.len())?;
            Ok(layers)
        })
        .transpose()?;
    let tiles: Vec<_> = screens
        .iter()
        .filter_map(|m| tile(m.display, m.area, area))
        .collect();
    let count = tiles.len();
    ensure!(count > 0, "Capture outside displays");
    let (send, receive) = mpsc::channel();
    let callback = RcBlock::new(
        move |content: *mut SCShareableContent, error: *mut NSError| {
            // Null content or a failed lookup is never a reason to retry unfiltered.
            let result = unsafe { content.as_ref() }
                .filter(|_| error.is_null())
                .context("Cannot enumerate ScreenCaptureKit windows")
                .and_then(|content| request(content, &tiles, layers.as_ref(), &send));
            if let Err(error) = result {
                let _ = send.send(Err(error));
            }
        },
    );
    d.live()?;
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(false,true,&callback);
    }
    let canvas = bitmap(
        area.width.into(),
        area.height.into(),
        CGImageAlphaInfo::NoneSkipLast,
    )?;
    // Black out gaps in a non-rectangular virtual desktop deterministically.
    CGContext::clear_rect(Some(&canvas), cg_rect(0, 0, area.width, area.height));
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut done = 0;
    while done < count {
        d.live()?;
        ensure!(Instant::now() < deadline, "ScreenCaptureKit timeout");
        match receive.try_recv() {
            Ok(result) => {
                let (part, image) = result?;
                CGContext::draw_image(
                    Some(&canvas),
                    cg_rect(
                        part.destination.0,
                        part.destination.1,
                        part.width,
                        part.height,
                    ),
                    Some(&image),
                );
                done += 1;
            }
            Err(mpsc::TryRecvError::Disconnected) => bail!("ScreenCaptureKit stopped"),
            // Pump the main queue as well as accepting off-thread replies.
            Err(mpsc::TryRecvError::Empty) => autoreleasepool(|_| {
                NSRunLoop::currentRunLoop()
                    .runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.008))
            }),
        }
    }
    session()?;
    ensure!(monitors()? == screens, "Displays changed during capture");
    check_window(guard, None)?;
    let result = png(&canvas, area)?;
    d.live()?;
    Ok(result)
}

#[cfg(test)]
#[test]
fn offscreen_rgb_preserves_row_order_and_omits_padding() -> Result<()> {
    let area = Rect {
        x: 0,
        y: 0,
        width: 3,
        height: 2,
    };
    let canvas = bitmap(3, 2, CGImageAlphaInfo::NoneSkipLast)?;
    for (y, red, blue) in [(0, 0., 1.), (1, 1., 0.)] {
        CGContext::set_rgb_fill_color(Some(&canvas), red, 0., blue, 1.);
        CGContext::fill_rect(Some(&canvas), cg_rect(0, y, 3, 1));
    }
    let bytes = png(&canvas, area)?;
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes)).read_info()?;
    let mut rgb = [0; 18];
    assert_eq!(
        decoder.next_frame(&mut rgb)?.color_type,
        png::ColorType::Rgb
    );
    assert_eq!(rgb[..9], [255, 0, 0].repeat(3));
    assert_eq!(rgb[9..], [0, 0, 255].repeat(3));
    Ok(())
}
