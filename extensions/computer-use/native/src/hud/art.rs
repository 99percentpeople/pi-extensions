//! Self-contained vector artwork. The three fixed labels use simple rounded
//! strokes so minimal SSH desktops need neither fonts nor a text runtime.
use tiny_skia::{
    Color, FillRule, GradientStop, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Point,
    RadialGradient, Rect, SpreadMode, Stroke, Transform,
};

pub const BANNER_WIDTH: u16 = 224;
pub const TIP: i16 = 20;

fn ink(r: u8, g: u8, b: u8, a: u8) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color_rgba8(r, g, b, a);
    paint
}

fn stroke(width: f32) -> Stroke {
    Stroke {
        width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Default::default()
    }
}

fn pill(image: &mut Pixmap, bounds: Rect, radius: f32, paint: &Paint) {
    let (l, t, r, b) = (bounds.left(), bounds.top(), bounds.right(), bounds.bottom());
    let k = 0.448 * radius;
    let mut p = PathBuilder::new();
    p.move_to(l + radius, t);
    p.line_to(r - radius, t);
    p.cubic_to(r - k, t, r, t + k, r, t + radius);
    p.line_to(r, b - radius);
    p.cubic_to(r, b - k, r - k, b, r - radius, b);
    p.line_to(l + radius, b);
    p.cubic_to(l + k, b, l, b - k, l, b - radius);
    p.line_to(l, t + radius);
    p.cubic_to(l, t + k, l + k, t, l + radius, t);
    p.close();
    image.fill_path(
        &p.finish().unwrap(),
        paint,
        FillRule::Winding,
        Transform::identity(),
        None,
    );
}

fn label(image: &mut Pixmap, text: &str, mut x: f32, scale: f32) {
    let paint = ink(241, 242, 255, 255);
    for letter in text.chars() {
        let mut p = PathBuilder::new();
        let advance = match letter {
            ' ' => {
                x += 4.5 * scale;
                continue;
            }
            'A' => {
                p.move_to(0., 10.);
                p.line_to(4., 0.);
                p.line_to(8., 10.);
                p.move_to(1.5, 6.5);
                p.line_to(6.5, 6.5);
                10.5
            }
            'I' | 'l' => {
                p.move_to(0., 0.);
                p.line_to(0., 10.);
                4.
            }
            'i' => {
                p.move_to(0., 0.2);
                p.line_to(0., 0.5);
                p.move_to(0., 3.);
                p.line_to(0., 10.);
                4.
            }
            'n' | 'r' => {
                p.move_to(0., 10.);
                p.line_to(0., 3.);
                p.move_to(0., 6.);
                p.quad_to(0.4, 3., 3., 3.);
                if letter == 'n' {
                    p.quad_to(5.5, 3., 5.5, 5.7);
                    p.line_to(5.5, 10.);
                    8.5
                } else {
                    5.2
                }
            }
            'c' => {
                p.move_to(5., 3.5);
                p.cubic_to(-1.5, 0.6, -1.5, 12.4, 5., 9.5);
                7.5
            }
            'o' => {
                p.push_oval(Rect::from_xywh(0., 3., 5.9, 7.).unwrap());
                8.5
            }
            't' => {
                p.move_to(0., 3.);
                p.line_to(4., 3.);
                p.move_to(1.4, 1.);
                p.line_to(1.4, 8.);
                p.quad_to(1.4, 10.5, 4., 9.8);
                6.2
            }
            'E' => {
                p.move_to(5.6, 0.);
                p.line_to(0., 0.);
                p.line_to(0., 10.);
                p.line_to(5.6, 10.);
                p.move_to(0., 5.);
                p.line_to(5., 5.);
                8.2
            }
            's' => {
                p.move_to(4.8, 3.5);
                p.cubic_to(-0.5, 1.3, -1.6, 5.7, 2.5, 6.5);
                p.cubic_to(6.5, 7.3, 5.6, 11.4, 0., 9.5);
                7.4
            }
            'e' => {
                p.move_to(5.2, 9.5);
                p.cubic_to(-1.5, 12.5, -1.5, 3., 3., 3.);
                p.quad_to(5.8, 3., 5.8, 6.4);
                p.line_to(0., 6.4);
                8.4
            }
            'x' => {
                p.move_to(0., 3.);
                p.line_to(5., 10.);
                p.move_to(5., 3.);
                p.line_to(0., 10.);
                7.7
            }
            _ => unreachable!("only the fixed HUD labels are supported"),
        };
        let transform = Transform::from_scale(scale, scale).post_translate(x, 17. - 5. * scale);
        image.stroke_path(&p.finish().unwrap(), &paint, &stroke(1.4), transform, None);
        x += advance * scale;
    }
}

pub fn banner() -> Pixmap {
    let mut image = Pixmap::new(BANNER_WIDTH.into(), 34).unwrap();
    pill(
        &mut image,
        Rect::from_xywh(0., 0., BANNER_WIDTH as f32, 34.).unwrap(),
        17.,
        &ink(32, 34, 48, 240),
    );
    image.fill_path(
        &PathBuilder::from_circle(17., 17., 3.5).unwrap(),
        &ink(163, 163, 255, 255),
        FillRule::Winding,
        Transform::identity(),
        None,
    );
    image.fill_rect(
        Rect::from_xywh(122., 10., 1., 14.).unwrap(),
        &ink(74, 82, 102, 255),
        Transform::identity(),
        None,
    );
    pill(
        &mut image,
        Rect::from_xywh(134., 8., 32., 18.).unwrap(),
        4.,
        &ink(64, 69, 87, 255),
    );
    label(&mut image, "AI in control", 29.5, 1.04);
    label(&mut image, "Esc", 140.5, 0.93);
    label(&mut image, "to exit", 172.5, 0.94);
    image
}

pub fn arrow(angle: i16) -> Pixmap {
    let mut image = halo(angle);
    let transform = Transform::from_rotate(angle as f32).post_translate(TIP as f32, TIP as f32);
    draw_tip(&mut image, transform);
    image
}

pub fn halo(angle: i16) -> Pixmap {
    let mut image = Pixmap::new(40, 40).unwrap();
    let transform = Transform::from_rotate(angle as f32).post_translate(TIP as f32, TIP as f32);
    let center = Point::from_xy(5.5, 5.5);
    let glow = Paint {
        shader: RadialGradient::new(
            center,
            center,
            12.5,
            vec![
                GradientStop::new(0., Color::from_rgba8(122, 117, 250, 64)),
                GradientStop::new(1., Color::from_rgba8(122, 117, 250, 0)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        )
        .unwrap(),
        ..Default::default()
    };
    image.fill_path(
        &PathBuilder::from_circle(5.5, 5.5, 12.5).unwrap(),
        &glow,
        FillRule::Winding,
        transform,
        None,
    );
    image
}

fn draw_tip(image: &mut Pixmap, transform: Transform) {
    let mut p = PathBuilder::new();
    p.move_to(0., 0.);
    p.line_to(13.5, 5.5);
    p.line_to(8., 8.);
    p.line_to(5.5, 13.5);
    p.close();
    let path = p.finish().unwrap();
    image.fill_path(
        &path,
        &ink(89, 87, 201, 255),
        FillRule::Winding,
        transform,
        None,
    );
    image.stroke_path(
        &path,
        &ink(255, 255, 255, 255),
        &stroke(1.25),
        transform,
        None,
    );
    let mut shine = PathBuilder::new();
    shine.move_to(1.5, 1.5);
    shine.line_to(12., 5.5);
    shine.line_to(7.8, 7.3);
    shine.close();
    image.fill_path(
        &shine.finish().unwrap(),
        &ink(143, 140, 255, 255),
        FillRule::Winding,
        transform,
        None,
    );
}

// A one-pixel-wide tile covers an edge of any monitor length.
pub fn edge(horizontal: bool, reverse: bool, alpha: bool) -> Pixmap {
    let size = if alpha { 14 } else { 1 };
    let mut image = if horizontal {
        Pixmap::new(1, size)
    } else {
        Pixmap::new(size, 1)
    }
    .unwrap();
    if !alpha {
        image.fill(Color::from_rgba8(89, 94, 140, 255));
        return image;
    }
    for (i, pixel) in image.pixels_mut().iter_mut().enumerate() {
        let t = if reverse { i } else { 13 - i } as f32 / 13.;
        *pixel = Color::from_rgba8(133, 145, 247, (59. * t * t) as u8)
            .premultiply()
            .to_color_u8();
    }
    image
}
