import Foundation
import Darwin
import Dispatch
import CoreGraphics
import ImageIO
import ApplicationServices
#if canImport(ScreenCaptureKit) && compiler(>=5.9)
import ScreenCaptureKit
#endif

typealias Object = [String: Any]
var request = try JSONSerialization.jsonObject(with: Data(base64Encoded: "__REQUEST__")!) as! Object
let serving = request["action"] as? String == "serve"
var action: String { request["action"] as! String }
func writeFrame(_ data: Data) {
    if serving { FileHandle.standardOutput.write(Data("PI1 \(data.count)\n".utf8)) }
    FileHandle.standardOutput.write(data)
}

var stepIndex: Int?
var interrupted: sig_atomic_t = 0
func fail(_ reason: String) -> Never {
    let prefix = stepIndex.map { "Step \($0): " } ?? ""
    FileHandle.standardError.write(Data((prefix + reason).utf8))
    exit(1)
}
func send(_ result: Object) throws {
    writeFrame(try JSONSerialization.data(withJSONObject: result))
}
func rect(_ bounds: CGRect) -> Object {
    return ["x": Int(bounds.minX), "y": Int(bounds.minY),
            "width": Int(bounds.width), "height": Int(bounds.height)]
}
func windows(owner: pid_t? = nil) -> [Object] {
    let info = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [Object] ?? []
    return info.compactMap { item -> Object? in
        if let pid = owner, (item[kCGWindowOwnerPID as String] as? pid_t) != pid { return nil }
        guard item[kCGWindowLayer as String] as? Int == 0,
              let number = item[kCGWindowNumber as String] as? Int,
              let fields = item[kCGWindowBounds as String] as? NSDictionary,
              let bounds = CGRect(dictionaryRepresentation: fields as CFDictionary),
              bounds.width > 0, bounds.height > 0 else { return nil }
        var w = rect(bounds)
        w["id"] = String(number)
        let name = item[kCGWindowName as String] as? String ?? item[kCGWindowOwnerName as String] as? String ?? ""
        w["title"] = String(name.prefix(240))
        return w
    }
}
func attribute(_ element: AXUIElement, _ name: String) -> CFTypeRef? {
    var value: CFTypeRef?
    guard AXUIElementCopyAttributeValue(element, name as CFString, &value) == .success else { return nil }
    return value
}
func axBounds(_ item: AXUIElement) -> Object? {
    guard let p = attribute(item, kAXPositionAttribute), CFGetTypeID(p) == AXValueGetTypeID(),
          let s = attribute(item, kAXSizeAttribute), CFGetTypeID(s) == AXValueGetTypeID() else { return nil }
    var point = CGPoint.zero, size = CGSize.zero
    guard AXValueGetValue(p as! AXValue, .cgPoint, &point),
          AXValueGetValue(s as! AXValue, .cgSize, &size),
          size.width > 0, size.height > 0 else { return nil }
    return rect(CGRect(origin: point, size: size))
}
func focus() -> Object {
    guard let appRef = attribute(AXUIElementCreateSystemWide(), kAXFocusedApplicationAttribute),
          CFGetTypeID(appRef) == AXUIElementGetTypeID() else { fail("Cannot identify focused application") }
    let app = appRef as! AXUIElement
    var pid: pid_t = 0
    guard AXUIElementGetPid(app, &pid) == .success,
          let winRef = attribute(app, kAXFocusedWindowAttribute), CFGetTypeID(winRef) == AXUIElementGetTypeID(),
          let frame = axBounds(winRef as! AXUIElement) else { fail("Cannot identify focused window") }
    let matches = windows(owner: pid).filter { item in
        ["x", "y", "width", "height"].allSatisfy { key in
            abs((item[key] as! Int) - (frame[key] as! Int)) <= 1
        }
    }
    guard let w = matches.first, let id = w["id"] as? String else { fail("Cannot match focused window") }
    var token = "mac:\(pid):\(id)"
    var result: Object = ["window": w]
    if let ref = attribute(app, kAXFocusedUIElementAttribute), CFGetTypeID(ref) == AXUIElementGetTypeID() {
        let el = ref as! AXUIElement
        let role = attribute(el, kAXRoleAttribute) as? String ?? ""
        let secure = (attribute(el, kAXSubroleAttribute) as? String) == "AXSecureTextField"
        let identifier = attribute(el, kAXIdentifierAttribute) as? String ?? ""
        var info: Object = ["role": role, "password": secure]
        token += ":\(role):\(identifier.prefix(96))"
        if let bounds = axBounds(el) {
            info["bounds"] = bounds
            token += ":\(bounds["x"] as! Int):\(bounds["y"] as! Int)"
        }
        if let enabled = attribute(el, kAXEnabledAttribute) as? Bool { info["enabled"] = enabled }
        if !secure, let title = attribute(el, kAXTitleAttribute) as? String { info["name"] = String(title.prefix(160)) }
        result["element"] = info
    }
    result["focusId"] = token
    return result
}
var lease: String? { (request["lease"] as? String).map { "/tmp/pi-computer-" + $0 } }
func active() -> Bool {
    if interrupted != 0 { return false }
    guard let dir = lease else { return true }
    return FileManager.default.fileExists(atPath: dir) && !FileManager.default.fileExists(atPath: dir + "/stop")
}
func keyboard(_ step: Object) throws {
    let action = step["action"] as! String
    var expected = step["focusId"] as? String
    func verify() {
        guard active() else { fail("Computer control stopped") }
        let current = focus()
        if let guardWindow = request["guard"] as? Object,
           (current["window"] as? Object)?["id"] as? String != guardWindow["id"] as? String {
            fail("Focus changed. Run focus again.")
        }
        if expected == nil { expected = current["focusId"] as? String }
        guard (current["focusId"] as? String) == expected else {
            fail("Focus changed. Run focus again.")
        }
        if action == "type", let el = current["element"] as? Object, el["password"] as? Bool == true {
            fail("Cannot type into a protected field")
        }
    }
    func press(_ code: CGKeyCode, _ flags: CGEventFlags, _ units: [UniChar] = []) {
        guard let down = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: true),
              let up = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: false) else {
            fail("Cannot create keyboard event")
        }
        for event in [down, up] {
            event.flags = flags
            if !units.isEmpty { event.keyboardSetUnicodeString(stringLength: units.count, unicodeString: units) }
            event.post(tap: .cghidEventTap)
        }
    }
    if action == "key" {
        let chord = (step["chord"] as! Object)["mac"] as! Object
        let masks: [String: CGEventFlags] = ["ctrl": .maskControl, "alt": .maskAlternate, "meta": .maskCommand, "shift": .maskShift]
        var flags = CGEventFlags()
        for name in chord["modifiers"] as! [String] { flags.insert(masks[name]!) }
        verify()
        press(CGKeyCode(chord["code"] as! Int), flags)
    } else {
        let text = step["text"] as! String
        let spacing = (step["typeDelayMs"] as? Int).map { Double($0) / 1000 } ?? 0.0025
        var previousBreak = false
        let scalars = Array(text.unicodeScalars)
        for (i, scalar) in scalars.enumerated() {
            let newline = scalar.value == 10
            if i % 32 == 0 || spacing >= 0.01 || newline || previousBreak { verify() }
            guard active() else { throw CocoaError(.userCancelled) }
            if newline { press(36, []) } else { press(0, [], Array(String(scalar).utf16)) }
            previousBreak = newline
            if i + 1 < scalars.count {
                let end = ProcessInfo.processInfo.systemUptime + (newline ? max(0.05, spacing) : spacing)
                while true {
                    let left = end - ProcessInfo.processInfo.systemUptime
                    if left <= 0 { break }
                    guard active() else { throw CocoaError(.userCancelled) }
                    Thread.sleep(forTimeInterval: min(left, 0.02))
                }
            }
        }
    }
}
func cursor() -> Object {
    guard let p = CGEvent(source: nil)?.location else { fail("No interactive cursor") }
    return ["x": Int(p.x), "y": Int(p.y)]
}
func canvas(_ width: Int, _ height: Int) -> CGContext {
    guard let context = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                                  space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)
    else { fail("Cannot allocate the screenshot") }
    return context
}
func writePNG(_ context: CGContext) {
    let output = NSMutableData()
    guard let destination = CGImageDestinationCreateWithData(output as CFMutableData, "public.png" as CFString, 1, nil),
          let result = context.makeImage() else { fail("Could not create PNG") }
    CGImageDestinationAddImage(destination, result, nil)
    guard CGImageDestinationFinalize(destination) else { fail("PNG encoding failed") }
    writeFrame(output as Data)
}

#if canImport(ScreenCaptureKit) && compiler(>=5.9)
@available(macOS 14.0, *)
func filteredCapture(_ area: CGRect, _ dir: String) async throws {
    let data = try Data(contentsOf: URL(fileURLWithPath: dir + "/layers"))
    let ids = try JSONDecoder().decode(Set<CGWindowID>.self, from: data)
    let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
    let excluded = content.windows.filter { ids.contains($0.windowID) }
    guard !ids.isEmpty, excluded.count == ids.count else { fail("Cannot identify the control indicator windows") }
    let context = canvas(Int(area.width), Int(area.height))
    var captured = false
    for display in content.displays {
        let bounds = CGDisplayBounds(display.displayID)
        let part = area.intersection(bounds)
        if part.isEmpty { continue }
        let filter = SCContentFilter(display: display, excludingWindows: excluded)
        let config = SCStreamConfiguration()
        config.showsCursor = false
        config.sourceRect = part.offsetBy(dx: -bounds.minX, dy: -bounds.minY)
        config.width = Int(part.width)
        config.height = Int(part.height)
        let image = try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: config)
        // Quartz screen coordinates start at the top, bitmap coordinates at the bottom.
        context.draw(image, in: CGRect(x: part.minX - area.minX, y: area.maxY - part.maxY,
                                       width: part.width, height: part.height))
        captured = true
    }
    guard captured, active() else { fail("Computer control stopped or display changed") }
    writePNG(context)
}
#endif

func capture(_ x: Int, _ y: Int, _ width: Int, _ height: Int) throws {
    guard active() else { fail("Computer control stopped") }
    if #available(macOS 14.0, *), let dir = lease {
        #if canImport(ScreenCaptureKit) && compiler(>=5.9)
        let done = DispatchSemaphore(value: 0)
        Task.detached {
            do {
                try await filteredCapture(CGRect(x: x, y: y, width: width, height: height), dir)
                done.signal()
            } catch { fail(error.localizedDescription) }
        }
        done.wait()
        return
        #else
        fail("Update Xcode Command Line Tools for ScreenCaptureKit capture")
        #endif
    }
    // Older macOS versions honor the non-shareable panels in screencapture.
    let manager = FileManager.default
    let dir = manager.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try manager.createDirectory(at: dir, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
    defer { try? manager.removeItem(at: dir) }
    let file = dir.appendingPathComponent("screen.png")
    let process = Process()
    process.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
    process.arguments = ["-x", "-R\(x),\(y),\(width),\(height)", file.path]
    try process.run()
    process.waitUntilExit()
    // Retina captures may have more pixels than the global Quartz point grid.
    guard process.terminationStatus == 0,
          let source = CGImageSourceCreateWithURL(file as CFURL, nil),
          let image = CGImageSourceCreateImageAtIndex(source, 0, nil)
    else { fail("Screen capture failed. Check Screen Recording permission.") }
    let context = canvas(width, height)
    context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
    writePNG(context)
}
func input(_ steps: [Object]) throws {
    signal(SIGTERM) { _ in interrupted = 1 }
    signal(SIGHUP) { _ in interrupted = 1 }
    let buttons: [String: (CGMouseButton, CGEventType, CGEventType, CGEventType)] = [
        "left": (.left, .leftMouseDown, .leftMouseDragged, .leftMouseUp),
        "right": (.right, .rightMouseDown, .rightMouseDragged, .rightMouseUp),
        "middle": (.center, .otherMouseDown, .otherMouseDragged, .otherMouseUp)
    ]
    var held: String?
    // Event-local flags never latch a global keyboard modifier.
    var modifiers = CGEventFlags()
    var point = CGEvent(source: nil)?.location ?? .zero
    func post(_ type: CGEventType, _ name: String, _ count: Int64 = 1) throws {
        guard let event = CGEvent(mouseEventSource: nil, mouseType: type, mouseCursorPosition: point,
                                  mouseButton: buttons[name]!.0) else { throw CocoaError(.fileWriteUnknown) }
        event.flags.formUnion(modifiers)
        event.setIntegerValueField(.mouseEventClickState, value: count)
        event.post(tap: .cghidEventTap)
    }
    func release() throws {
        guard let name = held else { return }
        point = CGEvent(source: nil)?.location ?? point
        try post(buttons[name]!.3, name)
        held = nil
        modifiers = []
    }
    defer { try? release() }
    func waitUntil(_ deadline: TimeInterval) throws {
        while true {
            guard active() else { throw CocoaError(.userCancelled) }
            let delay = deadline - ProcessInfo.processInfo.systemUptime
            if delay <= 0 { return }
            Thread.sleep(forTimeInterval: min(0.02, delay))
        }
    }
    func move(to target: CGPoint, steps: Any?, duration: Int?) throws {
        let name = held ?? "left"
        let event: CGEventType = held == nil ? .mouseMoved : buttons[name]!.2
        let from = CGEvent(source: nil)?.location ?? point
        let dx = target.x - from.x, dy = target.y - from.y
        if let fractions = steps as? [Double], duration != nil || dx * dx + dy * dy >= 64,
           let monitors = request["monitors"] as? [[String: Int]] {
            let start = ProcessInfo.processInfo.systemUptime
            for (i, step) in fractions.enumerated() {
                if let ms = duration { try waitUntil(start + Double(i + 1) * Double(ms) / Double(fractions.count + 1) / 1000) }
                guard active() else { throw CocoaError(.userCancelled) }
                let px = Int((from.x + CGFloat(step) * dx).rounded())
                let py = Int((from.y + CGFloat(step) * dy).rounded())
                if monitors.contains(where: { m in
                    px >= m["x"]! && px < m["x"]! + m["width"]! &&
                    py >= m["y"]! && py < m["y"]! + m["height"]!
                }) {
                    point = CGPoint(x: px, y: py)
                    try post(event, name)
                }
                if duration == nil { try waitUntil(start + Double(i + 1) / 60) }
            }
            if let ms = duration { try waitUntil(start + Double(ms) / 1000) }
        }
        guard active() else { throw CocoaError(.userCancelled) }
        if let dir = lease, held == nil, duration == nil, steps == nil, dx * dx + dy * dy >= 64 {
            let hint = "\(Int(target.x)) \(Int(target.y)) \(ProcessInfo.processInfo.systemUptime)"
            try? hint.write(toFile: dir + "/jump", atomically: true, encoding: .utf8)
        }
        guard active() else { throw CocoaError(.userCancelled) }
        point = target
        try post(event, name)
        usleep(12000)
    }
    func checkTarget(_ x: Int, _ y: Int) {
        guard let expected = request["guard"] as? Object else { return }
        let stack = windows()
        guard stack.contains(where: { NSDictionary(dictionary: expected).isEqual(to: $0) }) else {
            fail("Window changed. Observe again.")
        }
        let front = stack.first { item in
            let left = item["x"] as! Int, top = item["y"] as! Int
            return x >= left && x < left + (item["width"] as! Int)
                && y >= top && y < top + (item["height"] as! Int)
        }
        guard let current = front, current["id"] as? String == expected["id"] as? String else {
            fail("Target window is covered. Observe again.")
        }
    }
    for (index, step) in steps.enumerated() {
        if action == "sequence" { stepIndex = index + 1 }
        guard active() else { throw CocoaError(.userCancelled) }
        let kind = step["action"] as! String
        if kind == "wait" {
            try waitUntil(ProcessInfo.processInfo.systemUptime + Double(step["ms"] as! Int) / 1000)
            continue
        }
        if kind == "key" || kind == "type" {
            try keyboard(step)
            continue
        }
        if kind == "mouseup" {
            try release()
            continue
        }
        if let x = step["x"] as? Int, let y = step["y"] as? Int {
            try move(to: CGPoint(x: x, y: y), steps: step["motion"], duration: step["durationMs"] as? Int)
        } else if let actual = CGEvent(source: nil)?.location {
            point = actual
        } else { throw CocoaError(.userCancelled) }
        if held != nil { continue }
        let x = Int(point.x), y = Int(point.y)
        checkTarget(x, y)
        guard active() else { throw CocoaError(.userCancelled) }
        if kind == "move" { continue }
        modifiers = []
        let masks: [String: CGEventFlags] = ["shift": .maskShift, "ctrl": .maskControl, "alt": .maskAlternate]
        for key in step["modifiers"] as? [String] ?? [] { modifiers.insert(masks[key]!) }
        if kind == "scroll" {
            let delta = step["delta"] as! Int
            guard let event = CGEvent(scrollWheelEvent2Source: nil, units: .line, wheelCount: 1,
                                      wheel1: Int32(-delta), wheel2: 0, wheel3: 0) else { fail("Scroll failed") }
            event.location = point
            event.flags.formUnion(modifiers)
            event.post(tap: .cghidEventTap)
            modifiers = []
            continue
        }
        let name = step["button"] as! String
        let (_, down, _, up) = buttons[name]!
        if kind == "mousedown" {
            held = name
            try post(down, name)
            continue
        }
        for n in 1...(step["count"] as! Int) {
            if n > 1 { usleep(70000); checkTarget(x, y) }
            guard active() else { throw CocoaError(.userCancelled) }
            held = name
            try post(down, name, Int64(n))
            try waitUntil(ProcessInfo.processInfo.systemUptime + Double(step["holdMs"] as? Int ?? 20) / 1000)
            try post(up, name, Int64(n))
            held = nil
        }
        modifiers = []
    }
    stepIndex = nil
    try send(["cursor": cursor(), "completed": steps.count])
}
func run() throws {
    guard #available(macOS 10.15, *), CGSessionCopyCurrentDictionary() != nil else {
        fail("An active macOS 10.15+ graphical session is required")
    }
    let captureAllowed = CGPreflightScreenCaptureAccess()
    let inputAllowed = CGPreflightPostEventAccess()
    let axAllowed = AXIsProcessTrusted()
    if action == "status" || action == "windows" || action == "focus" {
        var ids = [CGDirectDisplayID](repeating: 0, count: 32)
        var count: UInt32 = 0
        guard CGGetActiveDisplayList(32, &ids, &count) == .success, count > 0 else { fail("No active displays") }
        let displays = ids.prefix(Int(count)).map { id -> Object in
            var item = rect(CGDisplayBounds(id))
            item["id"] = String(id)
            item["primary"] = id == CGMainDisplayID()
            return item
        }
        var notes: [String] = []
        if !captureAllowed { notes.append("Grant Screen Recording permission") }
        if !inputAllowed || !axAllowed { notes.append("Grant Accessibility permission") }
        var result: Object = ["monitors": displays, "cursor": cursor(), "capture": captureAllowed,
                              "mouse": inputAllowed, "keyboard": inputAllowed && axAllowed,
                              "focusAvailable": axAllowed, "listWindows": true, "uia": false, "notes": notes]
        if action == "windows" { result["windows"] = Array(windows().prefix(150)) }
        if action == "focus" && axAllowed { result["focused"] = focus() }
        try send(result)
        return
    }
    if action == "type" || action == "key" {
        guard inputAllowed && axAllowed else { fail("Accessibility permission required") }
        try keyboard(request)
        try send(["sent": true])
        return
    }
    if let expected = request["guard"] as? NSDictionary,
       !windows().contains(where: { expected.isEqual(to: $0) }) { fail("Window changed. Observe again.") }
    if action == "screenshot" {
        let x = request["x"] as! Int, y = request["y"] as! Int
        guard captureAllowed else { fail("Screen Recording permission required") }
        try capture(x, y, request["width"] as! Int, request["height"] as! Int)
    } else {
        guard inputAllowed else { fail("Accessibility permission required") }
        let steps = request["steps"] as? [Object] ?? [request]
        if !axAllowed && steps.contains(where: { ["key", "type"].contains($0["action"] as! String) }) {
            fail("Accessibility permission required for keyboard input")
        }
        try input(steps)
    }
}
// Keep the main dispatch queue available to ScreenCaptureKit. The worker is
// serial: a request owns the globals until its async capture has finished.
DispatchQueue.global().async {
    do {
        if serving {
            writeFrame(Data())
            while let line = readLine() {
                guard let data = Data(base64Encoded: line),
                      let next = try JSONSerialization.jsonObject(with: data) as? Object else { fail("Bad desktop request") }
                request = next
                try autoreleasepool { try run() }
            }
        } else { try run() }
        exit(0)
    } catch { fail(error.localizedDescription) }
}
dispatchMain()
