"""Included before linux.py for screenshots with an active indicator."""


def capture_layers(x, y, width, height, excluded, check_active):
    # Composite retains each mapped window's backing pixmap even where the
    # indicator covers it. Rebuild the visible stack without our own XIDs.
    import ctypes as c
    from ctypes import byref, c_int, c_ulong, c_void_p, c_double
    import cairo

    class Attributes(c.Structure):
        _fields_ = [(k, c_int) for k in ("x", "y", "w", "h", "border", "depth")] + [
            ("visual", c_void_p), ("root", c_ulong), ("kind", c_int), ("bit_gravity", c_int),
            ("gravity", c_int), ("backing", c_int), ("planes", c_ulong), ("pixel", c_ulong),
            ("save", c_int), ("colormap", c_ulong), ("installed", c_int), ("state", c_int),
            ("all_events", c.c_long), ("events", c.c_long), ("propagate", c.c_long),
            ("override", c_int), ("screen", c_void_p)]

    class Rectangle(c.Structure):
        _fields_ = [("x", c.c_short), ("y", c.c_short), ("w", c.c_ushort), ("h", c.c_ushort)]

    lib = c.CDLL("libX11.so.6")
    comp = c.CDLL("libXcomposite.so.1")
    shape = c.CDLL("libXext.so.6")
    cr = c.CDLL("libcairo.so.2")
    lib.XOpenDisplay.restype = cr.cairo_xlib_surface_create.restype = c_void_p
    cr.cairo_create.restype = cr.cairo_image_surface_create_for_data.restype = c_void_p
    shape.XShapeGetRectangles.restype = c.POINTER(Rectangle)
    lib.XDefaultRootWindow.restype = comp.XCompositeNameWindowPixmap.restype = c_ulong
    conn = c_void_p(lib.XOpenDisplay(None))
    if not conn:
        raise RuntimeError("Cannot open X11 display")
    root = lib.XDefaultRootWindow(conn)
    # Share Cairo's RGB buffer so only the requested rectangle is encoded.
    image = cairo.ImageSurface(cairo.FORMAT_RGB24, width, height)
    buf = (c.c_char * (image.get_stride() * height)).from_buffer(image.get_data())
    dest = c_void_p(cr.cairo_image_surface_create_for_data(buf, cairo.FORMAT_RGB24, width, height, image.get_stride()))
    ctx = c_void_p(cr.cairo_create(dest))
    children = c.POINTER(c_ulong)()
    parent, top, count = c_ulong(), c_ulong(), c.c_uint()
    if not lib.XQueryTree(conn, root, byref(top), byref(parent), byref(children), byref(count)):
        raise RuntimeError("Cannot enumerate the X11 desktop")
    order = list(children[:count.value])
    lib.XFree(children)

    def property32(wid, atom, kind):
        result = c.POINTER(c_ulong)()
        actual, size, length, rest = c_ulong(), c_int(), c_ulong(), c_ulong()
        lib.XGetWindowProperty(conn, wid, atom, 0, 1, 0, kind, byref(actual), byref(size),
                               byref(length), byref(rest), byref(result))
        value = result[0] if actual.value == kind and size.value == 32 and length.value else None
        lib.XFree(result)
        return value

    # A desktop manager usually supplies a wallpaper window or a root pixmap.
    # For a solid X root, read its color from an uncovered pixel.
    screen = Attributes()
    lib.XGetWindowAttributes(conn, root, byref(screen))
    bare = cairo.Region(cairo.RectangleInt(0, 0, screen.w, screen.h))
    stack = []
    for wid in order:
        a = Attributes()
        if not lib.XGetWindowAttributes(conn, wid, byref(a)) or a.kind != 1 or a.state != 2:
            continue
        bare.subtract(cairo.RectangleInt(a.x, a.y, a.w + 2 * a.border, a.h + 2 * a.border))
        if wid not in excluded:
            stack.append((wid, a))
    wallpaper = property32(root, lib.XInternAtom(conn, b"_XROOTPMAP_ID", 0), 20)  # XA_PIXMAP
    if wallpaper:
        src = c_void_p(cr.cairo_xlib_surface_create(conn, wallpaper, c_void_p(screen.visual), screen.w, screen.h))
        cr.cairo_set_source_surface(ctx, src, c_double(-x), c_double(-y))
        cr.cairo_paint(ctx)
        cr.cairo_surface_destroy(src)
    elif not bare.is_empty():
        r = max((bare.get_rectangle(i) for i in range(bare.num_rectangles())), key=lambda r: r.width * r.height)
        lib.XGetImage.restype = c_void_p
        sample = c_void_p(lib.XGetImage(conn, root, r.x + r.width // 2, r.y + r.height // 2,
                                        1, 1, c_ulong(-1), 2))
        if sample:
            rgb = lib.XGetPixel(sample, 0, 0)
            lib.XDestroyImage(sample)
            cr.cairo_set_source_rgb(ctx, *(c_double(((rgb >> shift) & 255) / 255) for shift in (16, 8, 0)))
            cr.cairo_paint(ctx)

    opacity = lib.XInternAtom(conn, b"_NET_WM_WINDOW_OPACITY", 0)
    for wid, a in stack:
        check_active()
        left, top = a.x - x, a.y - y
        w, h = a.w + 2 * a.border, a.h + 2 * a.border
        if left >= width or top >= height or left + w <= 0 or top + h <= 0:
            continue
        alpha = property32(wid, opacity, 6)  # XA_CARDINAL
        if alpha == 0:
            continue
        pixmap = comp.XCompositeNameWindowPixmap(conn, wid)
        src = c_void_p(cr.cairo_xlib_surface_create(conn, pixmap, c_void_p(a.visual), w, h))
        cr.cairo_save(ctx)
        n, ordering = c_int(), c_int()
        rects = shape.XShapeGetRectangles(conn, wid, 0, byref(n), byref(ordering))
        for i in range(n.value):
            r = rects[i]
            cr.cairo_rectangle(ctx, c_double(left + a.border + r.x), c_double(top + a.border + r.y),
                               c_double(r.w), c_double(r.h))
        lib.XFree(rects)
        cr.cairo_clip(ctx)
        cr.cairo_set_source_surface(ctx, src, c_double(left), c_double(top))
        cr.cairo_paint_with_alpha(ctx, c_double(1 if alpha is None else alpha / 0xffffffff))
        cr.cairo_restore(ctx)
        cr.cairo_surface_destroy(src)
        lib.XFreePixmap(conn, pixmap)
    cr.cairo_surface_flush(dest)
    if cr.cairo_status(ctx) or cr.cairo_surface_status(dest):
        raise RuntimeError("Cannot composite the desktop")
    cr.cairo_destroy(ctx)
    cr.cairo_surface_destroy(dest)
    lib.XCloseDisplay(conn)
    image.mark_dirty()
    return image
