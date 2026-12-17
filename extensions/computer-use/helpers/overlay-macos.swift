import AppKit
import Foundation

struct Frame: Decodable, Equatable { let x: Int, y: Int, angle: Int? }

struct Request: Decodable {
    let start: Frame
    let path: [Frame]?
    let preview: Bool
    let lease: String
}
let request = try JSONDecoder().decode(Request.self, from: Data(base64Encoded: "__REQUEST__")!)

final class IndicatorPanel: NSPanel {
    override var canBecomeKey: Bool { false }
    override var canBecomeMain: Bool { false }

    required init?(coder: NSCoder) { return nil }

    init(frame: NSRect, view: NSView) {
        super.init(contentRect: frame, styleMask: [.borderless, .nonactivatingPanel],
                   backing: .buffered, defer: false)
        backgroundColor = .clear
        isOpaque = false
        if #unavailable(macOS 14.0) { sharingType = .none }
        hasShadow = false
        hidesOnDeactivate = false
        ignoresMouseEvents = true
        isReleasedWhenClosed = false
        level = .statusBar
        collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle, .stationary]
        contentView = view
        orderFrontRegardless()
        displayIfNeeded()
    }

    // AppKit's default constraint can move a borderless panel below the menu bar.
    override func constrainFrameRect(_ frameRect: NSRect, to screen: NSScreen?) -> NSRect {
        frameRect
    }
}

func violet(_ alpha: CGFloat) -> NSColor {
    NSColor(srgbRed: 0.52, green: 0.57, blue: 0.97, alpha: alpha)
}

final class Glow: NSView {
    override func draw(_ dirtyRect: NSRect) {
        let w = bounds.width, h = bounds.height
        let fade = NSGradient(colors: [violet(0.23), violet(0.065), violet(0)])!
        fade.draw(in: NSRect(x: 0, y: 0, width: w, height: 14), angle: 90)
        fade.draw(in: NSRect(x: 0, y: h - 14, width: w, height: 14), angle: -90)
        fade.draw(in: NSRect(x: 0, y: 0, width: 14, height: h), angle: 0)
        fade.draw(in: NSRect(x: w - 14, y: 0, width: 14, height: h), angle: 180)
        let x = (w - 224) / 2, y = h - 44
        NSColor(srgbRed: 0.125, green: 0.133, blue: 0.188, alpha: 0.94).setFill()
        NSBezierPath(roundedRect: NSRect(x: x, y: y, width: 224, height: 34), xRadius: 17, yRadius: 17).fill()
        violet(1).setFill()
        NSBezierPath(ovalIn: NSRect(x: x+14, y: y+13.5, width: 7, height: 7)).fill()
        NSColor(srgbRed: 0.25, green: 0.27, blue: 0.34, alpha: 1).setFill()
        NSBezierPath(rect: NSRect(x: x+122, y: y+10, width: 1, height: 14)).fill()
        NSBezierPath(roundedRect: NSRect(x: x+134, y: y+8, width: 32, height: 18), xRadius: 4, yRadius: 4).fill()
        for (label, offset, size) in [("AI in control", 29, 13), ("Esc", 140, 12), ("to exit", 172, 12)] {
            (label as NSString).draw(at: NSPoint(x: x+CGFloat(offset), y: y+9), withAttributes: [
                .font: NSFont.systemFont(ofSize: CGFloat(size)), .foregroundColor: NSColor.white
            ])
        }
    }
}

final class Arrow: NSView {
    override var isFlipped: Bool { true }
    var angle = 0
    var haloOnly = false
    override func draw(_ dirtyRect: NSRect) {
        NSGraphicsContext.saveGraphicsState()
        defer { NSGraphicsContext.restoreGraphicsState() }
        NSGraphicsContext.current?.cgContext.clear(bounds)
        let transform = NSAffineTransform()
        transform.translateX(by: 20, yBy: 20)
        transform.rotate(byDegrees: CGFloat(angle))
        transform.concat()
        let halo = NSBezierPath(ovalIn: NSRect(x: -7, y: -7, width: 25, height: 25))
        NSGradient(starting: violet(0.25), ending: violet(0))?.draw(in: halo, relativeCenterPosition: .zero)
        if haloOnly { return }
        let path = NSBezierPath()
        path.move(to: .zero)
        path.line(to: NSPoint(x: 13.5, y: 5.5))
        path.line(to: NSPoint(x: 8, y: 8))
        path.line(to: NSPoint(x: 5.5, y: 13.5))
        path.close()
        NSColor(srgbRed: 0.35, green: 0.34, blue: 0.79, alpha: 1).setFill()
        path.fill()
        path.lineWidth = 1.25
        path.lineJoinStyle = .round
        NSColor.white.setStroke()
        path.stroke()
        let wing = NSBezierPath()
        wing.move(to: NSPoint(x: 1.5, y: 1.5))
        wing.line(to: NSPoint(x: 12, y: 5.5))
        wing.line(to: NSPoint(x: 7.8, y: 7.3))
        wing.close()
        violet(1).setFill()
        wing.fill()
    }
}

let app = NSApplication.shared
app.setActivationPolicy(.accessory)
let panels = NSScreen.screens.map { screen in
    IndicatorPanel(frame: screen.frame, view: Glow(frame: NSRect(origin: .zero, size: screen.frame.size)))
}
guard !panels.isEmpty else { exit(1) }
let lease = "/tmp/pi-computer-" + request.lease
let files = FileManager.default
guard mkdir(lease, 0o700) == 0 else { exit(1) }
defer { try? files.removeItem(atPath: lease) }
let pointer = Arrow(frame: NSRect(x: 0, y: 0, width: 40, height: 40))
let primaryHeight = CGDisplayBounds(CGMainDisplayID()).height
func location(_ frame: Frame) -> NSPoint {
    NSPoint(x: CGFloat(frame.x) - 20, y: primaryHeight - CGFloat(frame.y) - 20)
}
func fresh(_ path: String, _ seconds: Double) -> Bool {
    guard let attrs = try? files.attributesOfItem(atPath: path),
          let date = attrs[.modificationDate] as? Date else { return false }
    return -date.timeIntervalSinceNow < seconds
}
let marker = IndicatorPanel(frame: NSRect(origin: location(request.start), size: pointer.frame.size), view: pointer)
let layers = (panels + [marker]).map { $0.windowNumber }
try JSONEncoder().encode(layers).write(to: URL(fileURLWithPath: lease + "/layers"), options: .atomic)
let start = ProcessInfo.processInfo.systemUptime
var heartbeat = start
var last = request.start
var masked = false
var preview = request.preview
var previous = NSEvent.mouseLocation
var lastMotion = start, lastTick = start
var angle = 0.0, heading = 0.0
var lastReal = previous
var lastJump = 0.0
var flight: (origin: NSPoint, started: Double)?
func glide(_ mouse: NSPoint, _ now: Double) -> NSPoint {
    if mouse != lastReal {
        flight = nil
        if masked, hypot(mouse.x - lastReal.x, mouse.y - lastReal.y) >= 8,
           let hint = try? String(contentsOfFile: lease + "/jump", encoding: .utf8) {
            let parts = hint.split(separator: " ")
            if parts.count == 3, Int(parts[0]) == Int(mouse.x.rounded()),
               Int(parts[1]) == Int((primaryHeight - mouse.y).rounded()),
               let stamp = Double(parts[2]), stamp > lastJump, now >= stamp, now - stamp < 0.08 {
                lastJump = stamp
                flight = (previous, stamp)
            }
        }
        lastReal = mouse
    }
    guard let jump = flight else { return mouse }
    let t = (now - jump.started) / 0.08
    if t >= 1 { flight = nil; return mouse }
    let f = CGFloat(t * (2 - t))
    return NSPoint(x: jump.origin.x + (mouse.x - jump.origin.x) * f,
                   y: jump.origin.y + (mouse.y - jump.origin.y) * f)
}
func follow(_ mouse: NSPoint, _ now: Double) -> Frame {
    if !masked && !pointer.haloOnly {
        masked = CGDisplayHideCursor(CGMainDisplayID()) == .success
        // A background process may lack permission to mask the native cursor.
        pointer.haloOnly = !masked
        pointer.needsDisplay = true
    }
    let dx = Double(mouse.x - previous.x), dy = Double(previous.y - mouse.y)
    if dx != 0 || dy != 0 {
        heading = atan2(dy, dx) * 180 / .pi + 135
        lastMotion = now
    }
    if now - lastMotion > 0.045 { heading = 0 }
    let delta = (heading - angle + 540).truncatingRemainder(dividingBy: 360) - 180
    angle += delta * (1 - exp(-(now - lastTick) / 0.03))
    angle = (angle + 540).truncatingRemainder(dividingBy: 360) - 180
    lastTick = now
    previous = mouse
    return Frame(x: Int(mouse.x.rounded()), y: Int((primaryHeight - mouse.y).rounded()), angle: Int(angle.rounded()))
}
defer { if masked { CGDisplayShowCursor(CGMainDisplayID()) } }
while !files.fileExists(atPath: lease + "/stop") {
    let now = ProcessInfo.processInfo.systemUptime
    if request.preview && now - start > 12 { break }
    if CGEventSource.keyState(.hidSystemState, key: 53) {
        FileHandle.standardOutput.write(Data("PI-HUD-ESC\n".utf8))
        break
    }
    if now >= heartbeat {
        if !fresh(lease, 35) { break }
        FileHandle.standardOutput.write(Data((heartbeat == start ? "PI-HUD-READY\n" : ".\n").utf8))
        heartbeat = now + 0.25
    }
    autoreleasepool {
        let mouse = NSEvent.mouseLocation
        if mouse != previous { preview = false }
        let frame: Frame
        if preview, let path = request.path, !path.isEmpty {
            frame = path[Int((now - start) * 60) % path.count]
        } else {
            frame = follow(glide(mouse, now), now)
        }
        let p = location(frame)
        if frame != last {
            marker.setFrameOrigin(p)
            pointer.angle = frame.angle ?? 0
            pointer.needsDisplay = true
            last = frame
        }
        let near = preview && abs(mouse.x - p.x - 20) < 12 && abs(mouse.y - p.y - 20) < 12
        marker.alphaValue = near ? 0 : 1
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.008))
    }
}
marker.close()
for panel in panels { panel.close() }
