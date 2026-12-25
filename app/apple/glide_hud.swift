import QuartzCore
import AppKit
import ApplicationServices
import AVFoundation
import CoreGraphics
import Foundation

private struct GlideAnnotation {
    let kind: String
    let x: CGFloat
    let y: CGFloat
    let w: CGFloat
    let h: CGFloat
    let text: String
    let expiresAt: TimeInterval
}

private final class GlideAnnotationCanvas: NSView {
    var items: [GlideAnnotation] = []

    override func draw(_ dirtyRect: NSRect) {
        super.draw(dirtyRect)
        let now = Date().timeIntervalSince1970
        items.removeAll { $0.expiresAt < now }
        if items.isEmpty { return }
        let W = bounds.width
        let H = bounds.height

        for item in items {
            let rx = item.x * W
            let ry = H - (item.y * H)
            let rw = max(24.0, item.w * W)
            let rh = max(24.0, item.h * H)
            let rect = NSRect(x: rx - rw * 0.5, y: ry - rh * 0.5, width: rw, height: rh)

            NSColor.systemBlue.withAlphaComponent(0.14).setFill()
            NSColor.systemBlue.withAlphaComponent(0.92).setStroke()

            if item.kind == "circle" {
                let p = NSBezierPath(ovalIn: rect)
                p.lineWidth = 3.0
                p.fill()
                p.stroke()
            } else {
                let p = NSBezierPath(roundedRect: rect, xRadius: 12.0, yRadius: 12.0)
                p.lineWidth = 3.0
                p.fill()
                p.stroke()
            }

            if !item.text.isEmpty {
                let attrs: [NSAttributedString.Key: Any] = [
                    .font: NSFont.systemFont(ofSize: 13, weight: .semibold),
                    .foregroundColor: NSColor.white,
                ]
                let str = NSAttributedString(string: item.text, attributes: attrs)
                let sz = str.size()
                let pill = NSRect(x: rect.midX - (sz.width + 18) * 0.5, y: rect.maxY + 8, width: sz.width + 18, height: sz.height + 8)
                NSColor.black.withAlphaComponent(0.82).setFill()
                NSBezierPath(roundedRect: pill, xRadius: pill.height * 0.5, yRadius: pill.height * 0.5).fill()
                str.draw(at: NSPoint(x: pill.minX + 9, y: pill.minY + 4))
            }
        }
    }
}

/// Vouy's own pointer: a soft rounded arrow with a white edge. A label sits
/// beside it only while there is something to say. Its origin is the tip.
private final class VouyPointer: CALayer {
    private static let blue = NSColor(srgbRed: 0.18, green: 0.48, blue: 1, alpha: 1).cgColor
    private let edge = CAShapeLayer()
    private let arrow = CAShapeLayer()
    private let tag = CALayer()
    private let words = CATextLayer()
    private let still = NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
    private(set) var text = ""

    init(scale: CGFloat) {
        super.init()
        let quiet: [String: CAAction] = ["position": NSNull(), "bounds": NSNull(), "contents": NSNull(), "hidden": NSNull(), "opacity": NSNull(), "sublayers": NSNull()]
        for l in [self, edge, arrow, tag, words] { l.actions = quiet }
        let p = CGMutablePath()
        p.move(to: CGPoint(x: 5.5, y: -5.5))
        p.addLine(to: CGPoint(x: 22, y: -11.5))
        p.addLine(to: CGPoint(x: 14.5, y: -14.5))
        p.addLine(to: CGPoint(x: 11.5, y: -22))
        p.closeSubpath()
        for (layer, color, width) in [(edge, NSColor.white.cgColor, CGFloat(13)), (arrow, Self.blue, CGFloat(7.5))] {
            layer.path = p
            layer.fillColor = color
            layer.strokeColor = color
            layer.lineWidth = width
            layer.lineJoin = .round
            layer.contentsScale = scale
        }
        edge.shadowColor = NSColor.black.cgColor
        edge.shadowOpacity = 0.22
        edge.shadowRadius = 3
        edge.shadowOffset = CGSize(width: 0, height: -1)
        tag.backgroundColor = Self.blue
        tag.cornerRadius = 12
        words.font = NSFont.systemFont(ofSize: 12, weight: .semibold)
        words.fontSize = 12
        words.foregroundColor = NSColor.white.cgColor
        words.truncationMode = .end
        words.contentsScale = scale
        tag.addSublayer(words)
        addSublayer(tag)
        addSublayer(edge)
        addSublayer(arrow)
    }

    override init(layer: Any) { super.init(layer: layer) }
    required init?(coder: NSCoder) { nil }

    /// Puts the label on the side where there is room.
    func say(_ next: String, at tip: CGPoint, in area: CGSize) {
        text = next
        tag.isHidden = next.isEmpty
        guard !next.isEmpty else { return }
        let size = (next as NSString).size(withAttributes: [.font: NSFont.systemFont(ofSize: 12, weight: .semibold)])
        let w = min(240, ceil(size.width) + 2)
        words.string = next
        words.frame = CGRect(x: 11, y: 4.5, width: w, height: 15)
        let width = w + 22
        let x: CGFloat = tip.x + 26 + width > area.width ? -width - 6 : 26
        let y: CGFloat = tip.y - 50 < 0 ? 8 : -48
        tag.frame = CGRect(x: x, y: y, width: width, height: 24)
    }

    /// Glides there. Returns how long that takes.
    @discardableResult func go(to tip: CGPoint, jump: Bool) -> TimeInterval {
        let from = presentation()?.position ?? position
        position = tip
        let far = hypot(from.x - tip.x, from.y - tip.y)
        guard !jump, !still, far > 24 else { return 0 }
        let move = CABasicAnimation(keyPath: "position")
        move.fromValue = from
        move.toValue = tip
        move.duration = 0.26
        move.timingFunction = CAMediaTimingFunction(controlPoints: 0.23, 1, 0.32, 1)
        add(move, forKey: "go")
        return move.duration
    }

    func ripple(after delay: TimeInterval) {
        guard !still else { return }
        let ring = CAShapeLayer()
        ring.path = CGPath(ellipseIn: CGRect(x: -18, y: -18, width: 36, height: 36), transform: nil)
        ring.fillColor = Self.blue
        ring.opacity = 0
        insertSublayer(ring, at: 0)
        let grow = CABasicAnimation(keyPath: "transform.scale")
        grow.fromValue = 0.35
        grow.toValue = 1
        let fade = CABasicAnimation(keyPath: "opacity")
        fade.fromValue = 0.4
        fade.toValue = 0
        let both = CAAnimationGroup()
        both.animations = [grow, fade]
        both.duration = 0.28
        both.beginTime = CACurrentMediaTime() + delay
        ring.add(both, forKey: "ripple")
        DispatchQueue.main.asyncAfter(deadline: .now() + delay + 0.4) { ring.removeFromSuperlayer() }
    }
}

private final class GlideAnnotationOverlay {
    static let shared = GlideAnnotationOverlay()
    private var window: NSWindow?
    private var canvas: GlideAnnotationCanvas?
    private var clearTimer: Timer?

    private func ensureWindow() {
        if window != nil { return }
        guard let screen = NSScreen.screens.first else { return }
        let w = NSWindow(contentRect: screen.frame, styleMask: [.borderless], backing: .buffered, defer: false)
        w.isOpaque = false
        w.backgroundColor = .clear
        w.ignoresMouseEvents = true
        w.level = .screenSaver
        w.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .stationary]
        let c = GlideAnnotationCanvas(frame: NSRect(origin: .zero, size: screen.frame.size))
        w.contentView = c
        window = w
        canvas = c
    }

    private var pointer: VouyPointer?

    /// Shows the window over the whole main screen. Main thread only.
    private func raise() -> GlideAnnotationCanvas? {
        ensureWindow()
        guard let win = window, let c = canvas else { return nil }
        if let screen = NSScreen.screens.first {
            win.setFrame(screen.frame, display: false)
            c.frame = NSRect(origin: .zero, size: screen.frame.size)
        }
        c.wantsLayer = true
        win.orderFrontRegardless()
        clearTimer?.invalidate()
        clearTimer = Timer.scheduledTimer(withTimeInterval: 8, repeats: false) { [weak self] _ in self?.lower() }
        return c
    }

    private func lower() {
        clearTimer?.invalidate()
        canvas?.items.removeAll()
        canvas?.needsDisplay = true
        pointer?.removeFromSuperlayer()
        pointer = nil
        window?.orderOut(nil)
    }

    /// Moves Vouy's pointer. Without a place it stays, or starts at the mouse.
    func point(x: CGFloat?, y: CGFloat?, label: String?, click: Bool = false, jump: Bool = false) {
        DispatchQueue.main.async {
            guard let c = self.raise(), let root = c.layer, let win = self.window else { return }
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            let p: VouyPointer
            if let old = self.pointer {
                p = old
            } else {
                p = VouyPointer(scale: win.backingScaleFactor)
                let mouse = win.convertPoint(fromScreen: NSEvent.mouseLocation)
                p.position = CGPoint(x: min(max(mouse.x, 0), c.bounds.width), y: min(max(mouse.y, 0), c.bounds.height))
                p.zPosition = 10
                root.addSublayer(p)
                self.pointer = p
            }
            var tip = p.position
            if let x, let y { tip = CGPoint(x: x * c.bounds.width, y: (1 - y) * c.bounds.height) }
            p.say(label ?? p.text, at: tip, in: c.bounds.size)
            let wait = p.go(to: tip, jump: jump)
            if click { p.ripple(after: wait) }
            CATransaction.commit()
        }
    }

    func add(kind: String, x: CGFloat, y: CGFloat, w: CGFloat, h: CGFloat, text: String) {
        DispatchQueue.main.async {
            guard let c = self.raise() else { return }
            c.items.removeAll { $0.text.isEmpty }
            c.items.append(GlideAnnotation(kind: kind, x: x, y: y, w: w, h: h, text: text, expiresAt: Date().timeIntervalSince1970 + 5))
            c.needsDisplay = true
            DispatchQueue.main.asyncAfter(deadline: .now() + 5.1) { c.needsDisplay = true }
        }
    }

    /// Takes the overlay off the screen while a picture is taken, so the model
    /// never sees it. Returns once it is gone.
    func setCapturing(_ on: Bool) {
        let work = {
            GlideHUDController.shared.fade(on)
            guard let win = self.window else { return }
            win.alphaValue = on ? 0 : 1
            win.displayIfNeeded()
            CATransaction.flush()
        }
        if Thread.isMainThread { return work() }
        let done = DispatchSemaphore(value: 0)
        DispatchQueue.main.async { work(); done.signal() }
        _ = done.wait(timeout: .now() + 0.5)
    }

    func clear() {
        DispatchQueue.main.async { self.lower() }
    }
}

private final class GlideHUDPanel: NSPanel {
    var takesKeys = true
    override var canBecomeKey: Bool { takesKeys }
    override var canBecomeMain: Bool { false }
}

/// Small bars that follow the voice, or breathe while Vouy works.
private final class GlideWave: NSView {
    var press: (() -> Void)?
    private var bars: [CALayer] = []
    private var state = ""

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        for i in 0..<4 {
            let bar = CALayer()
            bar.cornerRadius = 1.25
            bar.bounds = CGRect(x: 0, y: 0, width: 2.5, height: 16)
            bar.position = CGPoint(x: bounds.midX - 6.75 + CGFloat(i) * 4.5, y: bounds.midY)
            layer?.addSublayer(bar)
            bars.append(bar)
        }
        show(level: 0, on: false, busy: false)
    }

    required init?(coder: NSCoder) { nil }

    /// Core Animation moves the bars, so a working panel costs nothing.
    func show(level: Float, on: Bool, busy: Bool) {
        let still = NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
        let next = busy ? "busy" : on ? "on" : "off"
        let changed = next != state
        guard changed || on else { return }
        state = next
        let shape: [CGFloat] = [0.6, 1, 0.85, 0.5]
        CATransaction.begin()
        CATransaction.setAnimationDuration(still ? 0 : 0.1)
        for (i, bar) in bars.enumerated() {
            if changed {
                bar.removeAnimation(forKey: "breathe")
                bar.backgroundColor = NSColor.white.withAlphaComponent(on || busy ? 0.95 : 0.45).cgColor
            }
            let loud = CGFloat(min(1, max(0, level * 2.4))) * shape[i]
            bar.transform = CATransform3DMakeScale(1, busy ? 0.4 : on ? 0.28 + 0.72 * loud : [0.3, 0.62, 0.45, 0.25][i], 1)
            if changed && busy && !still {
                let up = CABasicAnimation(keyPath: "transform.scale.y")
                up.fromValue = 0.25
                up.toValue = 0.85
                up.duration = 0.42
                up.autoreverses = true
                up.repeatCount = .infinity
                up.timeOffset = Double(i) * 0.14
                up.timingFunction = CAMediaTimingFunction(name: .easeInEaseOut)
                bar.add(up, forKey: "breathe")
            }
        }
        CATransaction.commit()
    }

    override func mouseDown(with event: NSEvent) { press?() }
    override func resetCursorRects() { addCursorRect(bounds, cursor: .pointingHand) }
    override func isAccessibilityElement() -> Bool { true }
    override func accessibilityRole() -> NSAccessibility.Role? { .button }
    override func accessibilityPerformPress() -> Bool { press?(); return true }
}

/// Counts from the top, so the panel grows down without moving its rows.
private final class TopDown: NSView {
    override var isFlipped: Bool { true }
}

private struct GlideTurn: Equatable {
    let user: Bool
    let text: String
}

/// The small dark glass panel at the top of the screen. It is one row until
/// there is something to read, then a compact chat opens below the row.
private final class GlideHUDController: NSObject, NSTextFieldDelegate {
    static let shared = GlideHUDController()
    private static let width: CGFloat = 372
    private static let bar: CGFloat = 46
    private static let most: CGFloat = 300
    private let lock = NSLock()
    private var events: [String] = []
    private var isOpen = false
    /// Tells the app at once that an event waits.
    var wake: (@convention(c) () -> Void)?
    private var panel: GlideHUDPanel?
    private var field: NSTextField?
    private var wave: GlideWave?
    private var more: NSButton?
    private var main: NSButton?
    private var chat: NSScrollView?
    private var page: TopDown?
    private var go: NSButton?
    private var labels = [String: String]()
    private var models = [String]()
    private var selectedModel = ""
    private var dictating = false
    private var flags: Int32 = 0
    private var shownIcon = ""
    private var lastTranscript = ""
    private var turns: [GlideTurn] = []
    private var question = ""
    private var action = ""
    private var thinking = false
    private var tall: CGFloat = 0
    private var folded = false
    private var escMonitors: [Any] = []
    private var lastEsc: TimeInterval = 0

    private var busy: Bool { flags & 2 != 0 || flags & 4 != 0 }
    private var asking: Bool { flags & 32 != 0 }
    private var typed: String { field?.stringValue.trimmingCharacters(in: .whitespacesAndNewlines) ?? "" }

    private func label(_ key: String) -> String { labels[key] ?? key }

    private func pushEvent(_ dict: [String: Any]) {
        guard let data = try? JSONSerialization.data(withJSONObject: dict), let s = String(data: data, encoding: .utf8) else { return }
        lock.lock()
        events.append(s)
        let tell = wake
        lock.unlock()
        tell?()
    }

    func popEvent() -> String? {
        lock.lock()
        defer { lock.unlock() }
        return events.isEmpty ? nil : events.removeFirst()
    }

    func setWake(_ call: (@convention(c) () -> Void)?) {
        lock.lock()
        wake = call
        lock.unlock()
    }

    func openState() -> Bool {
        lock.lock()
        defer { lock.unlock() }
        return isOpen
    }

    private func setOpen(_ on: Bool) {
        lock.lock()
        isOpen = on
        lock.unlock()
    }

    func fade(_ away: Bool) { panel?.alphaValue = away ? 0 : 1 }

    /// Gives the keyboard back to the app behind, so typed text lands there.
    func releaseKeys() {
        guard let panel, panel.isKeyWindow else { return }
        panel.makeFirstResponder(nil)
        panel.takesKeys = false
        panel.orderOut(nil)
        panel.orderFrontRegardless()
        panel.takesKeys = true
    }

    // MARK: menu

    @objc private func toggleDictation() {
        dictating.toggle()
        field?.isEditable = !dictating
        if dictating { panel?.makeFirstResponder(nil) } else { field?.stringValue = "" }
        pushEvent(["type": "dictation", "enabled": dictating])
    }

    @objc private func copyText() {
        let text = dictating ? typed : turns.last { !$0.user }?.text ?? typed
        guard !text.isEmpty else { return }
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
    }

    @objc private func newChat() { pushEvent(["type": "new_chat"]) }

    @objc private func toggleFold() {
        folded.toggle()
        layout(animated: true)
    }

    @objc private func chooseModel(_ sender: NSMenuItem) {
        selectedModel = sender.title
        pushEvent(["type": "model", "model": selectedModel])
    }

    @objc private func toggleThinking() {
        thinking.toggle()
        pushEvent(["type": "toggle_mode"])
    }

    @objc private func closeAll() {
        if busy { pushEvent(["type": "stop"]) }
        hide()
        pushEvent(["type": "close"])
    }

    @objc private func showMenu() {
        guard let button = more else { return }
        let menu = NSMenu()
        menu.autoenablesItems = false
        func item(_ name: String, _ symbol: String, _ action: Selector?) -> NSMenuItem {
            let entry = NSMenuItem(title: label(name), action: action, keyEquivalent: "")
            entry.target = self
            entry.image = NSImage(systemSymbolName: symbol, accessibilityDescription: nil)
            menu.addItem(entry)
            return entry
        }
        if !turns.isEmpty {
            _ = item("New chat", "square.and.pencil", #selector(newChat))
            _ = item(folded ? "Show chat" : "Hide chat", folded ? "chevron.down" : "chevron.up", #selector(toggleFold))
            _ = item("Copy", "doc.on.doc", #selector(copyText))
            menu.addItem(.separator())
        }
        let model = item("Model", "slider.horizontal.3", nil)
        let choices = NSMenu()
        for name in models {
            let option = NSMenuItem(title: name, action: #selector(chooseModel(_:)), keyEquivalent: "")
            option.target = self
            option.state = name == selectedModel ? .on : .off
            choices.addItem(option)
        }
        model.submenu = choices
        item("Thinking", "hourglass", #selector(toggleThinking)).state = thinking ? .on : .off
        item("Dictation", "text.cursor", #selector(toggleDictation)).state = dictating ? .on : .off
        menu.addItem(.separator())
        _ = item("Close", "xmark", #selector(closeAll))
        menu.popUp(positioning: nil, at: NSPoint(x: 0, y: button.bounds.maxY + 6), in: button)
    }

    // MARK: building

    /// Real glass where the system has it, a strong blur before that. Both are
    /// dark enough for white text over any window.
    private func surface(_ inside: NSView) -> NSView {
        #if compiler(>=6.2)
        if #available(macOS 26.0, *), !NSWorkspace.shared.accessibilityDisplayShouldReduceTransparency {
            let glass = NSGlassEffectView(frame: inside.frame)
            glass.cornerRadius = Self.bar / 2
            glass.tintColor = NSColor(white: 0.05, alpha: 0.44)
            glass.wantsLayer = true
            glass.layer?.cornerRadius = Self.bar / 2
            glass.layer?.cornerCurve = .continuous
            glass.layer?.masksToBounds = true
            inside.wantsLayer = true
            inside.layer?.cornerRadius = Self.bar / 2
            inside.layer?.cornerCurve = .continuous
            inside.layer?.masksToBounds = true
            glass.contentView = inside
            return glass
        }
        #endif
        let blur = NSVisualEffectView(frame: inside.frame)
        blur.material = .hudWindow
        blur.blendingMode = .behindWindow
        blur.state = .active
        blur.wantsLayer = true
        blur.layer?.cornerRadius = Self.bar / 2
        blur.layer?.cornerCurve = .continuous
        blur.layer?.masksToBounds = true
        let shade = NSView(frame: blur.bounds)
        shade.wantsLayer = true
        shade.layer?.backgroundColor = NSColor(white: 0.05, alpha: 0.66).cgColor
        shade.autoresizingMask = [.width, .height]
        blur.addSubview(shade)
        inside.autoresizingMask = [.width, .height]
        blur.addSubview(inside)
        return blur
    }

    private func round(_ button: NSButton, _ color: NSColor) {
        button.title = ""
        button.isBordered = false
        button.wantsLayer = true
        button.layer?.backgroundColor = color.cgColor
        button.layer?.cornerRadius = button.frame.height / 2
    }

    private func build() {
        if panel != nil { return }
        let w = Self.width, h = Self.bar
        let area = NSScreen.main?.visibleFrame ?? NSRect(x: 0, y: 0, width: 1440, height: 900)
        let p = GlideHUDPanel(contentRect: NSRect(x: area.midX - w / 2, y: area.maxY - h - 10, width: w, height: h), styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        p.appearance = NSAppearance(named: .darkAqua)
        p.isOpaque = false
        p.backgroundColor = .clear
        p.hasShadow = true
        p.level = .statusBar
        p.becomesKeyOnlyIfNeeded = true
        p.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .stationary]
        p.isMovableByWindowBackground = true

        let inside = TopDown(frame: NSRect(x: 0, y: 0, width: w, height: h))

        let wave = GlideWave(frame: NSRect(x: 8, y: 8, width: 30, height: 30))
        wave.press = { [weak self] in self?.pushEvent(["type": "toggle_voice"]) }
        inside.addSubview(wave)

        let field = NSTextField(frame: NSRect(x: 44, y: 13.5, width: w - 44 - 78, height: 19))
        field.isBordered = false
        field.drawsBackground = false
        field.focusRingType = .none
        field.font = .systemFont(ofSize: 14, weight: .medium)
        field.textColor = .white
        field.cell?.isScrollable = true
        field.cell?.lineBreakMode = .byTruncatingTail
        field.delegate = self
        field.target = self
        field.action = #selector(submit)
        field.wantsLayer = true
        inside.addSubview(field)

        let more = NSButton(frame: NSRect(x: w - 72, y: 9, width: 28, height: 28))
        round(more, .clear)
        more.imagePosition = .imageOnly
        more.image = NSImage(systemSymbolName: "ellipsis", accessibilityDescription: nil)
        more.symbolConfiguration = .init(pointSize: 13, weight: .semibold)
        more.contentTintColor = NSColor.white.withAlphaComponent(0.7)
        more.target = self
        more.action = #selector(showMenu)
        inside.addSubview(more)

        let main = NSButton(frame: NSRect(x: w - 38, y: 8, width: 30, height: 30))
        round(main, .white)
        main.imagePosition = .imageOnly
        main.contentTintColor = .black
        main.target = self
        main.action = #selector(pressMain)
        inside.addSubview(main)

        let chat = NSScrollView(frame: NSRect(x: 0, y: h, width: w, height: 0))
        chat.drawsBackground = false
        chat.hasVerticalScroller = false
        chat.autohidesScrollers = true
        chat.scrollerStyle = .overlay
        chat.automaticallyAdjustsContentInsets = false
        let page = TopDown(frame: NSRect(x: 0, y: 0, width: w, height: 0))
        chat.documentView = page
        inside.addSubview(chat)

        let go = NSButton(frame: NSRect(x: 0, y: 0, width: 90, height: 30))
        round(go, .white)
        go.target = self
        go.action = #selector(allow)
        go.isHidden = true
        inside.addSubview(go)

        p.contentView = surface(inside)
        (panel, self.field, self.more, self.wave, self.main, self.chat, self.page, self.go) = (p, field, more, wave, main, chat, page, go)
    }

    /// Draws the turns. What was said last is in view.
    private func fill() {
        guard let page, let chat else { return }
        page.subviews.forEach { $0.removeFromSuperview() }
        let w = Self.width
        var y: CGFloat = 2
        for turn in turns.suffix(30) + (question.isEmpty ? [] : [GlideTurn(user: false, text: question)]) {
            let text = NSTextField(wrappingLabelWithString: turn.text)
            text.font = .systemFont(ofSize: 13)
            text.textColor = NSColor.white.withAlphaComponent(turn.user ? 0.98 : 0.92)
            text.isSelectable = true
            let room = turn.user ? w - 110 : w - 36
            let size = text.cell?.cellSize(forBounds: NSRect(x: 0, y: 0, width: room, height: 4000)) ?? .zero
            let (tw, th) = (ceil(min(size.width, room)), ceil(size.height))
            if turn.user {
                let bubble = TopDown(frame: NSRect(x: w - 14 - tw - 22, y: y, width: tw + 22, height: th + 12))
                bubble.wantsLayer = true
                bubble.layer?.backgroundColor = NSColor.white.withAlphaComponent(0.14).cgColor
                bubble.layer?.cornerRadius = min(14, (th + 12) / 2)
                bubble.layer?.cornerCurve = .continuous
                text.frame = NSRect(x: 11, y: 6, width: tw, height: th)
                bubble.addSubview(text)
                page.addSubview(bubble)
                y += th + 12 + 8
            } else {
                text.frame = NSRect(x: 18, y: y, width: room, height: th)
                page.addSubview(text)
                y += th + 10
            }
        }
        tall = y + 4
        page.frame = NSRect(x: 0, y: 0, width: w, height: tall)
        chat.contentView.scroll(to: NSPoint(x: 0, y: max(0, tall - min(tall, Self.most))))
        chat.reflectScrolledClipView(chat.contentView)
    }

    private func layout(animated: Bool) {
        guard let panel, let go, let chat else { return }
        let empty = turns.isEmpty && question.isEmpty
        let shown = empty || (folded && question.isEmpty) ? 0 : min(tall, Self.most)
        let foot: CGFloat = action.isEmpty ? 0 : 42
        // The chat has its full size at once, and the growing window uncovers it.
        chat.isHidden = shown == 0
        chat.hasVerticalScroller = false
        chat.frame = NSRect(x: 0, y: Self.bar, width: Self.width, height: shown)
        chat.contentView.scroll(to: NSPoint(x: 0, y: max(0, tall - shown)))
        go.isHidden = action.isEmpty
        if !action.isEmpty {
            go.attributedTitle = NSAttributedString(string: action, attributes: [.font: NSFont.systemFont(ofSize: 13, weight: .medium), .foregroundColor: NSColor.black])
            let gw = ceil(go.attributedTitle.size().width) + 30
            go.frame = NSRect(x: Self.width - gw - 12, y: Self.bar + shown, width: gw, height: 30)
        }
        let height = Self.bar + shown + foot
        var frame = panel.frame
        guard abs(frame.height - height) > 0.5 else { return }
        frame.origin.y = frame.maxY - height
        frame.size.height = height
        guard animated, !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion else {
            panel.setFrame(frame, display: true)
            return panel.invalidateShadow()
        }
        NSAnimationContext.runAnimationGroup({ how in
            how.duration = 0.22
            how.timingFunction = CAMediaTimingFunction(controlPoints: 0.23, 1, 0.32, 1)
            panel.animator().setFrame(frame, display: true)
        }, completionHandler: { panel.invalidateShadow() })
    }

    private func setIcon() {
        let next = !typed.isEmpty && !dictating ? "arrow.up" : busy || asking ? "stop.fill" : "xmark"
        guard next != shownIcon else { return }
        shownIcon = next
        let name = label(next == "stop.fill" ? "Stop" : next == "xmark" ? "Close" : "Send")
        main?.image = NSImage(systemSymbolName: next, accessibilityDescription: name)
        main?.symbolConfiguration = .init(pointSize: next == "stop.fill" ? 11 : 13, weight: .bold)
        main?.toolTip = name
        // Close is quiet. White is for the one thing to do.
        main?.layer?.backgroundColor = (next == "xmark" ? NSColor.white.withAlphaComponent(0.14) : .white).cgColor
        main?.contentTintColor = next == "xmark" ? .white : .black
    }

    // MARK: what the app calls

    func show(modelsJson: String, selected: String) {
        setOpen(true)
        DispatchQueue.main.async {
            self.build()
            self.updateModels(modelsJson: modelsJson, selected: selected)
            self.flags = 0
            self.question = ""
            self.action = ""
            self.fill()
            self.layout(animated: false)
            self.setIcon()
            guard let panel = self.panel else { return }
            if NSWorkspace.shared.accessibilityDisplayShouldReduceMotion {
                panel.makeKeyAndOrderFront(nil)
            } else {
                let rest = panel.frame
                panel.setFrameOrigin(NSPoint(x: rest.minX, y: rest.minY + 10))
                panel.alphaValue = 0
                panel.makeKeyAndOrderFront(nil)
                NSAnimationContext.runAnimationGroup { how in
                    how.duration = 0.2
                    how.timingFunction = CAMediaTimingFunction(controlPoints: 0.23, 1, 0.32, 1)
                    panel.animator().alphaValue = 1
                    panel.animator().setFrameOrigin(rest.origin)
                }
            }
            // Ready to type at once.
            panel.makeFirstResponder(self.field)
            guard self.escMonitors.isEmpty else { return }
            let esc: (NSEvent) -> Void = { ev in
                guard ev.keyCode == 53 else { return }
                let now = ev.timestamp
                if now - self.lastEsc < 1 {
                    self.lastEsc = 0
                    self.pushEvent(["type": "stop"])
                } else {
                    self.lastEsc = now
                }
            }
            if let m = NSEvent.addGlobalMonitorForEvents(matching: .keyDown, handler: esc) { self.escMonitors.append(m) }
            if let m = NSEvent.addLocalMonitorForEvents(matching: .keyDown, handler: { esc($0); return $0 }) { self.escMonitors.append(m) }
        }
    }

    func hide() {
        setOpen(false)
        DispatchQueue.main.async {
            GlideAnnotationOverlay.shared.clear()
            self.escMonitors.forEach(NSEvent.removeMonitor)
            self.escMonitors = []
            guard let panel = self.panel, panel.isVisible else { return }
            NSAnimationContext.runAnimationGroup({ how in
                how.duration = NSWorkspace.shared.accessibilityDisplayShouldReduceMotion ? 0 : 0.14
                panel.animator().alphaValue = 0
            }, completionHandler: {
                // Opened again before it was gone.
                if self.openState() { panel.alphaValue = 1 } else { panel.orderOut(nil) }
            })
        }
    }

    private func updateModels(modelsJson: String, selected: String) {
        guard let data = modelsJson.data(using: .utf8), let info = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return }
        models = info["models"] as? [String] ?? []
        labels = info["labels"] as? [String: String] ?? [:]
        selectedModel = selected
        thinking = info["thinking"] as? Bool ?? false
        dictating = false
        field?.isEditable = true
        more?.toolTip = label("More")
        more?.setAccessibilityLabel(label("More"))
        wave?.toolTip = label("Voice")
        wave?.setAccessibilityLabel(label("Voice"))
    }

    /// `state` is JSON: the grey hint, the turns and an open question. The turns
    /// are only there when they changed.
    func setState(state: String, transcript: String, flags: Int32, level: Float) {
        guard let info = (try? JSONSerialization.jsonObject(with: Data(state.utf8))) as? [String: Any] else { return }
        DispatchQueue.main.async {
            guard let field = self.field else { return }
            self.flags = flags
            if self.dictating && !transcript.isEmpty {
                field.stringValue = transcript
                field.currentEditor()?.selectedRange = NSRange(location: (transcript as NSString).length, length: 0)
            } else if !transcript.isEmpty && (field.stringValue.isEmpty || field.stringValue == self.lastTranscript) {
                field.stringValue = transcript
                field.currentEditor()?.selectedRange = NSRange(location: (transcript as NSString).length, length: 0)
            } else if transcript.isEmpty && !self.lastTranscript.isEmpty && field.stringValue == self.lastTranscript {
                field.stringValue = ""
            }
            self.lastTranscript = transcript
            let hint = info["hint"] as? String ?? ""
            if field.placeholderAttributedString?.string != hint {
                if !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion {
                    let soft = CATransition()
                    soft.duration = 0.14
                    field.layer?.add(soft, forKey: "hint")
                }
                field.placeholderAttributedString = NSAttributedString(string: hint, attributes: [.font: NSFont.systemFont(ofSize: 14, weight: .medium), .foregroundColor: NSColor.white.withAlphaComponent(0.7)])
            }
            self.wave?.show(level: level, on: flags & 1 != 0, busy: flags & 2 != 0 && !self.asking)
            let ask = info["ask"] as? String ?? ""
            let button = info["button"] as? String ?? ""
            let next = (info["turns"] as? [[String: Any]])?.map { GlideTurn(user: $0["user"] as? Bool ?? false, text: $0["text"] as? String ?? "") } ?? self.turns
            if next != self.turns || ask != self.question || button != self.action {
                if next.count > self.turns.count { self.folded = false }
                self.turns = next
                self.question = ask
                self.action = button
                self.fill()
                self.layout(animated: true)
            }
            self.setIcon()
        }
    }

    func controlTextDidChange(_ obj: Notification) { setIcon() }

    /// Escape in an empty field closes the panel.
    func control(_ control: NSControl, textView: NSTextView, doCommandBy command: Selector) -> Bool {
        guard command == #selector(NSResponder.cancelOperation(_:)), !busy, !asking else { return false }
        if typed.isEmpty { closeAll() } else { field?.stringValue = ""; setIcon() }
        return true
    }

    @objc private func allow() { pushEvent(["type": "confirm", "yes": true]) }

    @objc private func pressMain() {
        if shownIcon == "arrow.up" {
            submit()
        } else if asking || busy {
            pushEvent(["type": "stop"])
        } else {
            closeAll()
        }
    }

    /// Also while it works: the new words change what it does.
    @objc private func submit() {
        guard let field else { return }
        let text = typed
        if text.isEmpty { return }
        if dictating { copyText(); return }
        field.stringValue = ""
        releaseKeys()
        setIcon()
        pushEvent(["type": "submit", "text": text])
    }
}

/// Whether an app with this name is on this Mac.
private func hasApp(_ name: String) -> Bool {
    let want = name.lowercased()
    if NSWorkspace.shared.runningApplications.contains(where: { $0.activationPolicy == .regular && $0.localizedName?.lowercased() == want }) { return true }
    let home = NSHomeDirectory()
    for dir in ["/Applications", "/System/Applications", "/System/Applications/Utilities", "/Applications/Utilities", home + "/Applications", "/System/Library/CoreServices", "/System/Volumes/Preboot/Cryptexes/App/System/Applications"] {
        if (try? FileManager.default.contentsOfDirectory(atPath: dir))?.contains(where: { $0.lowercased() == want + ".app" }) == true { return true }
    }
    return false
}

/// What only AppKit can do. Reading, clicking and typing are in `src/desktop`.
private func show(_ dict: [String: Any]) -> Bool {
    let label = dict["label"] as? String
    let number = { (key: String) in (dict[key] as? NSNumber).map { CGFloat($0.doubleValue) } }
    let size = CGDisplayBounds(CGMainDisplayID()).size
    /// Values over 1 are points.
    func share(_ x: String, _ y: String) -> (CGFloat, CGFloat)? {
        guard let a = number(x), let b = number(y) else { return nil }
        let points = a > 1 || b > 1
        return (min(1, max(0, points ? a / max(1, size.width) : a)), min(1, max(0, points ? b / max(1, size.height) : b)))
    }
    switch dict["op"] as? String ?? "" {
    case "activity":
        GlideAnnotationOverlay.shared.point(x: nil, y: nil, label: label)
    case "pointer":
        guard let at = share("x", "y") else { return false }
        let to = share("to_x", "to_y") ?? at
        GlideAnnotationOverlay.shared.point(x: to.0, y: to.1, label: label, click: dict["click"] as? Bool ?? false)
    case "capturing":
        GlideAnnotationOverlay.shared.setCapturing(dict["on"] as? Bool ?? false)
    case "release":
        let work = { GlideHUDController.shared.releaseKeys() }
        if Thread.isMainThread { work() } else { DispatchQueue.main.sync(execute: work) }
    case "ask_access":
        DispatchQueue.main.async { _ = AXIsProcessTrustedWithOptions([kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String: true] as CFDictionary) }
    case "fix_access":
        guard !AXIsProcessTrusted() else { break }
        DispatchQueue.global(qos: .userInitiated).async {
            // An older copy of Vouy can still be in the list. It looks turned on
            // but counts for nothing, so it goes first and this copy is added.
            if let id = Bundle.main.bundleIdentifier {
                let clean = Process()
                clean.executableURL = URL(fileURLWithPath: "/usr/bin/tccutil")
                clean.arguments = ["reset", "Accessibility", id]
                clean.standardOutput = nil
                try? clean.run()
                clean.waitUntilExit()
            }
            DispatchQueue.main.async {
                _ = AXIsProcessTrustedWithOptions([kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String: true] as CFDictionary)
                if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility") { NSWorkspace.shared.open(url) }
            }
        }
    case "annotate":
        guard let at = share("x", "y") else { return false }
        GlideAnnotationOverlay.shared.add(kind: dict["kind"] as? String ?? "box", x: at.0, y: at.1, w: number("w") ?? 0.14, h: number("h") ?? 0.08, text: dict["text"] as? String ?? "")
    default:
        return false
    }
    return true
}

@_cdecl("vouy_glide_query")
public func vouyGlideQuery(_ what: UnsafePointer<CChar>?, _ name: UnsafePointer<CChar>?, _ buf: UnsafeMutablePointer<CChar>?, _ cap: Int) -> Int {
    guard let what, let buf, cap > 1 else { return 0 }
    var answer: [String: Any] = [:]
    switch String(cString: what) {
    case "has_app": answer = ["ok": hasApp(name.map { String(cString: $0) } ?? "")]
    default: return 0
    }
    guard let data = try? JSONSerialization.data(withJSONObject: answer), data.count < cap else { return 0 }
    data.withUnsafeBytes { _ = memcpy(buf, $0.baseAddress!, data.count) }
    buf[data.count] = 0
    return data.count
}

@_cdecl("vouy_glide_hud_show")
public func vouyGlideHudShow(_ modelsJson: UnsafePointer<CChar>?, _ selected: UnsafePointer<CChar>?) {
    let m = modelsJson.map { String(cString: $0) } ?? "[]"
    let s = selected.map { String(cString: $0) } ?? ""
    GlideHUDController.shared.show(modelsJson: m, selected: s)
}

@_cdecl("vouy_glide_hud_hide")
public func vouyGlideHudHide() {
    GlideHUDController.shared.hide()
}

@_cdecl("vouy_glide_hud_is_open")
public func vouyGlideHudIsOpen() -> Int32 {
    return GlideHUDController.shared.openState() ? 1 : 0
}

@_cdecl("vouy_glide_hud_set_state")
public func vouyGlideHudSetState(_ status: UnsafePointer<CChar>?, _ transcript: UnsafePointer<CChar>?, _ flags: Int32, _ level: Float) {
    let st = status.map { String(cString: $0) } ?? ""
    let tr = transcript.map { String(cString: $0) } ?? ""
    GlideHUDController.shared.setState(state: st, transcript: tr, flags: flags, level: level)
}

@_cdecl("vouy_glide_hud_poll_event")
public func vouyGlideHudPollEvent(_ buf: UnsafeMutablePointer<CChar>?, _ cap: Int) -> Int {
    guard let ev = GlideHUDController.shared.popEvent(), let buf = buf, cap > 1 else { return 0 }
    let utf8 = Array(ev.utf8)
    let n = min(utf8.count, cap - 1)
    if n > 0 {
        _ = utf8.withUnsafeBytes { ptr in memcpy(buf, ptr.baseAddress!, n) }
    }
    buf[n] = 0
    return n
}

@_cdecl("vouy_glide_exec_action")
public func vouyGlideExecAction(_ jsonPtr: UnsafePointer<CChar>?) -> Int32 {
    guard let jsonPtr = jsonPtr,
          let data = String(cString: jsonPtr).data(using: .utf8),
          let dict = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return 0 }
    return show(dict) ? 1 : 0
}

@_cdecl("vouy_glide_clear_annotations")
public func vouyGlideClearAnnotations() {
    GlideAnnotationOverlay.shared.clear()
}

@_cdecl("vouy_glide_on_event")
public func vouyGlideOnEvent(_ call: (@convention(c) () -> Void)?) {
    GlideHUDController.shared.setWake(call)
}
