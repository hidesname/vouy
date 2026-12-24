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
    private var phase: Double = 0

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        for _ in 0..<5 {
            let bar = CALayer()
            bar.cornerRadius = 1.25
            layer?.addSublayer(bar)
            bars.append(bar)
        }
        show(level: 0, on: false, busy: false)
    }

    required init?(coder: NSCoder) { nil }

    func show(level: Float, on: Bool, busy: Bool) {
        phase += 0.55
        let still = NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
        CATransaction.begin()
        CATransaction.setAnimationDuration(still ? 0 : 0.12)
        for (i, bar) in bars.enumerated() {
            var h: CGFloat = 3
            if busy && !still {
                h = 7 + 5 * CGFloat(sin(phase + Double(i) * 0.9))
            } else if on {
                let shape: [CGFloat] = [0.5, 0.85, 1, 0.8, 0.45]
                h = 5 + 13 * CGFloat(min(1, max(0, level * 2.2))) * shape[i]
            }
            bar.backgroundColor = NSColor.white.withAlphaComponent(on || busy ? 0.95 : 0.4).cgColor
            bar.frame = CGRect(x: 4 + CGFloat(i) * 4.5, y: (bounds.height - h) / 2, width: 2.5, height: h)
        }
        CATransaction.commit()
    }

    override func mouseDown(with event: NSEvent) { press?() }
    override func resetCursorRects() { addCursorRect(bounds, cursor: .pointingHand) }
    override func isAccessibilityElement() -> Bool { true }
    override func accessibilityRole() -> NSAccessibility.Role? { .button }
    override func accessibilityPerformPress() -> Bool { press?(); return true }
}

/// The small dark pill at the top of the screen.
private final class GlideHUDController: NSObject, NSTextFieldDelegate {
    static let shared = GlideHUDController()
    private static let width: CGFloat = 340
    private static let bar: CGFloat = 44
    private let lock = NSLock()
    private var events: [String] = []
    private var isOpen = false
    private var panel: GlideHUDPanel?
    private var row: NSView?
    private var field: NSTextField?
    private var wave: GlideWave?
    private var more: NSButton?
    private var main: NSButton?
    private var answer: NSTextField?
    private var go: NSButton?
    private var labels = [String: String]()
    private var models = [String]()
    private var selectedModel = ""
    private var dictating = false
    private var flags: Int32 = 0
    private var shownIcon = ""
    private var lastTranscript = ""
    private var escMonitors: [Any] = []
    private var lastEsc: TimeInterval = 0

    private var busy: Bool { flags & 2 != 0 || flags & 4 != 0 }
    private var asking: Bool { flags & 32 != 0 }

    private func label(_ key: String) -> String { labels[key] ?? key }

    private func pushEvent(_ dict: [String: Any]) {
        guard let data = try? JSONSerialization.data(withJSONObject: dict), let s = String(data: data, encoding: .utf8) else { return }
        lock.lock()
        events.append(s)
        lock.unlock()
    }

    func popEvent() -> String? {
        lock.lock()
        defer { lock.unlock() }
        return events.isEmpty ? nil : events.removeFirst()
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
        let said = answer?.stringValue ?? ""
        let text = said.isEmpty ? field?.stringValue ?? "" : said
        guard !text.isEmpty else { return }
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
    }

    @objc private func chooseModel(_ sender: NSMenuItem) {
        selectedModel = sender.title
        pushEvent(["type": "model", "model": selectedModel])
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
        let model = item("Model", "cpu", nil)
        let choices = NSMenu()
        for name in models {
            let option = NSMenuItem(title: name, action: #selector(chooseModel(_:)), keyEquivalent: "")
            option.target = self
            option.state = name == selectedModel ? .on : .off
            choices.addItem(option)
        }
        model.submenu = choices
        item("Dictation", "text.cursor", #selector(toggleDictation)).state = dictating ? .on : .off
        _ = item("Copy", "doc.on.doc", #selector(copyText))
        menu.addItem(.separator())
        _ = item("Close", "xmark", #selector(closeAll))
        menu.popUp(positioning: nil, at: NSPoint(x: 0, y: -6), in: button)
    }

    // MARK: building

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

        let back = NSVisualEffectView(frame: NSRect(x: 0, y: 0, width: w, height: h))
        back.material = .hudWindow
        back.blendingMode = .behindWindow
        back.state = .active
        back.wantsLayer = true
        back.layer?.cornerRadius = h / 2
        back.layer?.masksToBounds = true
        let shade = NSView(frame: back.bounds)
        shade.wantsLayer = true
        shade.layer?.backgroundColor = NSColor(white: 0.05, alpha: 0.62).cgColor
        shade.autoresizingMask = [.width, .height]
        back.addSubview(shade)

        let row = NSView(frame: back.bounds)
        back.addSubview(row)

        let field = NSTextField(frame: NSRect(x: 18, y: 12.5, width: w - 18 - 108, height: 19))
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
        row.addSubview(field)

        let more = NSButton(frame: NSRect(x: w - 104, y: 8, width: 28, height: 28))
        more.title = ""
        more.isBordered = false
        more.imagePosition = .imageOnly
        more.image = NSImage(systemSymbolName: "ellipsis", accessibilityDescription: nil)
        more.symbolConfiguration = .init(pointSize: 13, weight: .semibold)
        more.contentTintColor = NSColor.white.withAlphaComponent(0.6)
        more.target = self
        more.action = #selector(showMenu)
        row.addSubview(more)

        let wave = GlideWave(frame: NSRect(x: w - 74, y: 8, width: 30, height: 28))
        wave.press = { [weak self] in self?.pushEvent(["type": "toggle_voice"]) }
        row.addSubview(wave)

        let main = NSButton(frame: NSRect(x: w - 38, y: 7, width: 30, height: 30))
        main.title = ""
        main.isBordered = false
        main.imagePosition = .imageOnly
        main.wantsLayer = true
        main.layer?.backgroundColor = NSColor.white.cgColor
        main.layer?.cornerRadius = 15
        main.contentTintColor = .black
        main.target = self
        main.action = #selector(pressMain)
        row.addSubview(main)

        let answer = NSTextField(wrappingLabelWithString: "")
        answer.font = .systemFont(ofSize: 13)
        answer.textColor = NSColor.white.withAlphaComponent(0.92)
        answer.maximumNumberOfLines = 7
        answer.isSelectable = true
        answer.isHidden = true
        back.addSubview(answer)

        let go = NSButton(title: "", target: self, action: #selector(allow))
        go.isBordered = false
        go.wantsLayer = true
        go.layer?.backgroundColor = NSColor.white.cgColor
        go.layer?.cornerRadius = 14
        go.isHidden = true
        back.addSubview(go)

        p.contentView = back
        (panel, self.row, self.field, self.more, self.wave, self.main, self.answer, self.go) = (p, row, field, more, wave, main, answer, go)
    }

    /// The pill stays where it is and grows down when there is an answer.
    private func layout() {
        guard let panel, let answer, let go, let row else { return }
        let w = Self.width
        let text = answer.stringValue
        var extra: CGFloat = 0
        if !text.isEmpty {
            let size = answer.cell?.cellSize(forBounds: NSRect(x: 0, y: 0, width: w - 36, height: 200)) ?? .zero
            let line = ceil(min(size.height, 126))
            let foot: CGFloat = asking ? 38 : 0
            extra = line + 14 + foot
            answer.frame = NSRect(x: 18, y: 14 + foot, width: w - 36, height: line)
        }
        answer.isHidden = text.isEmpty
        go.isHidden = !asking || text.isEmpty
        if !go.isHidden {
            go.attributedTitle = NSAttributedString(string: label("Continue"), attributes: [.font: NSFont.systemFont(ofSize: 13, weight: .medium), .foregroundColor: NSColor.black])
            let gw = ceil(go.attributedTitle.size().width) + 28
            go.frame = NSRect(x: w - gw - 12, y: 10, width: gw, height: 28)
        }
        let height = Self.bar + extra
        row.frame = NSRect(x: 0, y: extra, width: w, height: Self.bar)
        var frame = panel.frame
        guard abs(frame.height - height) > 0.5 else { return }
        frame.origin.y = frame.maxY - height
        frame.size.height = height
        panel.setFrame(frame, display: true)
        panel.invalidateShadow()
    }

    private func setIcon() {
        let typed = !(field?.stringValue.trimmingCharacters(in: .whitespaces).isEmpty ?? true)
        let next = busy || asking ? "stop.fill" : typed && !dictating ? "arrow.up" : "xmark"
        guard next != shownIcon else { return }
        shownIcon = next
        let name = label(next == "stop.fill" ? "Stop" : next == "xmark" ? "Close" : "Send")
        main?.image = NSImage(systemSymbolName: next, accessibilityDescription: name)
        main?.symbolConfiguration = .init(pointSize: next == "stop.fill" ? 11 : 13, weight: .bold)
        main?.toolTip = name
    }

    // MARK: what the app calls

    func show(modelsJson: String, selected: String) {
        setOpen(true)
        DispatchQueue.main.async {
            self.build()
            self.updateModels(modelsJson: modelsJson, selected: selected)
            self.flags = 0
            self.answer?.stringValue = ""
            self.layout()
            self.setIcon()
            self.panel?.orderFrontRegardless()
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
            self.panel?.orderOut(nil)
            GlideAnnotationOverlay.shared.clear()
            self.escMonitors.forEach(NSEvent.removeMonitor)
            self.escMonitors = []
        }
    }

    private func updateModels(modelsJson: String, selected: String) {
        guard let data = modelsJson.data(using: .utf8), let info = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return }
        models = info["models"] as? [String] ?? []
        labels = info["labels"] as? [String: String] ?? [:]
        selectedModel = selected
        dictating = false
        field?.isEditable = true
        more?.toolTip = label("More")
        more?.setAccessibilityLabel(label("More"))
        wave?.toolTip = label("Voice")
        wave?.setAccessibilityLabel(label("Voice"))
    }

    /// `status` holds the grey hint and, after a unit separator, the answer below it.
    func setState(status: String, transcript: String, flags: Int32, level: Float) {
        DispatchQueue.main.async {
            guard let field = self.field, let answer = self.answer else { return }
            self.flags = flags
            let parts = status.split(separator: "\u{1F}", maxSplits: 1, omittingEmptySubsequences: false).map(String.init)
            let hint = parts.first ?? ""
            let said = parts.count > 1 ? parts[1] : ""
            if self.dictating && !transcript.isEmpty {
                field.stringValue = transcript
            } else if field.currentEditor() == nil {
                if !transcript.isEmpty && transcript != self.lastTranscript {
                    field.stringValue = transcript
                } else if transcript.isEmpty && !self.lastTranscript.isEmpty && field.stringValue == self.lastTranscript {
                    field.stringValue = ""
                }
            }
            self.lastTranscript = transcript
            if field.placeholderAttributedString?.string != hint {
                field.placeholderAttributedString = NSAttributedString(string: hint, attributes: [.font: NSFont.systemFont(ofSize: 14, weight: .medium), .foregroundColor: NSColor.white.withAlphaComponent(0.62)])
            }
            self.wave?.show(level: level, on: flags & 1 != 0, busy: flags & 2 != 0 && !self.asking)
            if answer.stringValue != said || self.go?.isHidden == self.asking {
                answer.stringValue = said
                self.layout()
            }
            self.setIcon()
        }
    }

    func controlTextDidChange(_ obj: Notification) { setIcon() }

    @objc private func allow() { pushEvent(["type": "confirm", "yes": true]) }

    @objc private func pressMain() {
        if asking || busy {
            pushEvent(["type": "stop"])
        } else if shownIcon == "arrow.up" {
            submit()
        } else {
            closeAll()
        }
    }

    @objc private func submit() {
        guard let field, !busy, !asking else { return }
        let text = field.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        if text.isEmpty { return }
        if dictating { copyText(); return }
        field.stringValue = ""
        releaseKeys()
        setIcon()
        pushEvent(["type": "submit", "text": text])
    }
}

private func keyCodeForName(_ name: String) -> CGKeyCode? {
    switch name.lowercased() {
    case "a": return 0
    case "s": return 1
    case "d": return 2
    case "f": return 3
    case "h": return 4
    case "g": return 5
    case "z": return 6
    case "x": return 7
    case "c": return 8
    case "v": return 9
    case "b": return 11
    case "q": return 12
    case "w": return 13
    case "e": return 14
    case "r": return 15
    case "y": return 16
    case "t": return 17
    case "1": return 18
    case "2": return 19
    case "3": return 20
    case "4": return 21
    case "6": return 22
    case "5": return 23
    case "9": return 25
    case "7": return 26
    case "8": return 28
    case "0": return 29
    case "o": return 31
    case "u": return 32
    case "i": return 34
    case "p": return 35
    case "return", "enter": return 36
    case "l": return 37
    case "j": return 38
    case "k": return 40
    case "n": return 45
    case "m": return 46
    case "tab": return 48
    case "space": return 49
    case "delete", "backspace": return 51
    case "escape", "esc": return 53
    case "forwarddelete": return 117
    case "home": return 115
    case "end": return 119
    case "pageup": return 116
    case "pagedown": return 121
    case "=", "plus", "equal": return 24
    case "-", "minus": return 27
    case "[": return 33
    case "]": return 30
    case "'": return 39
    case ";": return 41
    case "\\": return 42
    case ",", "comma": return 43
    case "/", "slash": return 44
    case ".", "period": return 47
    case "`": return 50
    case "f1": return 122
    case "f2": return 120
    case "f3": return 99
    case "f4": return 118
    case "f5": return 96
    case "f6": return 97
    case "f7": return 98
    case "f8": return 100
    case "f9": return 101
    case "f10": return 109
    case "f11": return 103
    case "f12": return 111
    case "left": return 123
    case "right": return 124
    case "down": return 125
    case "up": return 126
    default: return nil
    }
}

/// A place as parts of the screen. Values over 1 are points, as `read_ui` gives them.
private func screenShare(_ x: Double, _ y: Double) -> (CGFloat, CGFloat) {
    let size = CGDisplayBounds(CGMainDisplayID()).size
    let points = x > 1 || y > 1
    let sx = points ? CGFloat(x) / max(1, size.width) : CGFloat(x)
    let sy = points ? CGFloat(y) / max(1, size.height) : CGFloat(y)
    return (max(0, min(1, sx)), max(0, min(1, sy)))
}

/// The name of the control at a point on the screen, for the label of the pointer.
private func controlName(at pt: CGPoint) -> String? {
    guard AXIsProcessTrusted() else { return nil }
    let all = AXUIElementCreateSystemWide()
    AXUIElementSetMessagingTimeout(all, 0.12)
    var found: AXUIElement?
    guard AXUIElementCopyElementAtPosition(all, Float(pt.x), Float(pt.y), &found) == .success, let el = found else { return nil }
    AXUIElementSetMessagingTimeout(el, 0.12)
    func read(_ key: String) -> String? {
        var ref: CFTypeRef?
        guard AXUIElementCopyAttributeValue(el, key as CFString, &ref) == .success, let s = ref as? String else { return nil }
        let line = s.split(whereSeparator: \.isNewline).first.map(String.init)?.trimmingCharacters(in: .whitespaces) ?? ""
        return line.isEmpty ? nil : line
    }
    // Only controls. The text of a field could be private.
    guard let role = read(kAXRoleAttribute), ["AXButton", "AXLink", "AXCheckBox", "AXRadioButton", "AXPopUpButton", "AXMenuButton", "AXMenuItem", "AXMenuBarItem", "AXTab"].contains(role) else { return nil }
    return (read(kAXTitleAttribute) ?? read(kAXDescriptionAttribute)).map { $0.count > 26 ? $0.prefix(25) + "…" : $0 }
}

private func screenPoint(_ rx: Double, _ ry: Double) -> CGPoint {
    let (nx, ny) = screenShare(rx, ry)
    let bounds = CGDisplayBounds(CGMainDisplayID())
    let x = bounds.origin.x + bounds.size.width * nx
    let y = bounds.origin.y + bounds.size.height * ny
    return CGPoint(x: x, y: y)
}

private func execDesktopAction(_ dict: [String: Any]) -> Bool {
    guard let op = dict["op"] as? String else { return false }
    let src = CGEventSource(stateID: .hidSystemState)
    let label = dict["label"] as? String
    if ["click", "double_click", "right_click", "middle_click", "drag", "scroll", "type", "key"].contains(op) {
        guard AXIsProcessTrusted() else { return false }
        GlideScreen.shared.makeReady()
    }

    switch op {
    case "open_app":
        guard let appName = dict["app"] as? String, !appName.isEmpty else { return false }
        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: "/usr/bin/open")
        proc.arguments = ["-a", appName]
        do { try proc.run(); return true } catch { return false }

    case "open_url":
        guard let urlStr = dict["url"] as? String, let url = URL(string: urlStr) else { return false }
        return NSWorkspace.shared.open(url)

    case "move":
        let (sx, sy) = screenShare(dict["x"] as? Double ?? 0.5, dict["y"] as? Double ?? 0.5)
        GlideAnnotationOverlay.shared.point(x: sx, y: sy, label: label)
        let pt = screenPoint(dict["x"] as? Double ?? 0.5, dict["y"] as? Double ?? 0.5)
        CGEvent(mouseEventSource: src, mouseType: .mouseMoved, mouseCursorPosition: pt, mouseButton: .left)?.post(tap: .cghidEventTap)
        return true

    case "click", "double_click", "right_click", "middle_click":
        let pt = screenPoint(dict["x"] as? Double ?? 0.5, dict["y"] as? Double ?? 0.5)
        let (sx, sy) = screenShare(dict["x"] as? Double ?? 0.5, dict["y"] as? Double ?? 0.5)
        var says = label
        if let named = dict["label_named"] as? String, let name = controlName(at: pt) { says = named.replacingOccurrences(of: "{what}", with: name) }
        GlideAnnotationOverlay.shared.point(x: sx, y: sy, label: says, click: true)
        // Pressing the control itself leaves the person's mouse alone.
        if op == "click", let handle = (dict["handle"] as? NSNumber)?.uint64Value, GlideScreen.shared.press(handle) { return true }
        if !Thread.isMainThread { usleep(60_000) }
        CGEvent(mouseEventSource: src, mouseType: .mouseMoved, mouseCursorPosition: pt, mouseButton: .left)?.post(tap: .cghidEventTap)
        let isRight = op == "right_click"
        let middle = op == "middle_click"
        let downType: CGEventType = middle ? .otherMouseDown : isRight ? .rightMouseDown : .leftMouseDown
        let upType: CGEventType = middle ? .otherMouseUp : isRight ? .rightMouseUp : .leftMouseUp
        let btn: CGMouseButton = middle ? .center : isRight ? .right : .left
        let clicks = op == "double_click" ? 2 : 1
        for c in 1...clicks {
            if let down = CGEvent(mouseEventSource: src, mouseType: downType, mouseCursorPosition: pt, mouseButton: btn) {
                down.setIntegerValueField(.mouseEventClickState, value: Int64(c))
                down.post(tap: .cghidEventTap)
            }
            if let up = CGEvent(mouseEventSource: src, mouseType: upType, mouseCursorPosition: pt, mouseButton: btn) {
                up.setIntegerValueField(.mouseEventClickState, value: Int64(c))
                up.post(tap: .cghidEventTap)
            }
        }
        return true

    case "drag":
        guard let x = (dict["x1"] ?? dict["x"]) as? Double, let y = (dict["y1"] ?? dict["y"]) as? Double,
              let tx = (dict["x2"] ?? dict["to_x"]) as? Double, let ty = (dict["y2"] ?? dict["to_y"]) as? Double else { return false }
        let p1 = screenPoint(x, y)
        let p2 = screenPoint(tx, ty)
        let (a, z) = (screenShare(x, y), screenShare(tx, ty))
        GlideAnnotationOverlay.shared.point(x: a.0, y: a.1, label: label)
        if !Thread.isMainThread { usleep(120_000) }
        CGEvent(mouseEventSource: src, mouseType: .leftMouseDown, mouseCursorPosition: p1, mouseButton: .left)?.post(tap: .cghidEventTap)
        let steps = 10
        for i in 1...steps {
            let t = CGFloat(i) / CGFloat(steps)
            let pt = CGPoint(x: p1.x + (p2.x - p1.x) * t, y: p1.y + (p2.y - p1.y) * t)
            CGEvent(mouseEventSource: src, mouseType: .leftMouseDragged, mouseCursorPosition: pt, mouseButton: .left)?.post(tap: .cghidEventTap)
            GlideAnnotationOverlay.shared.point(x: a.0 + (z.0 - a.0) * t, y: a.1 + (z.1 - a.1) * t, label: label, jump: true)
            usleep(8000)
        }
        CGEvent(mouseEventSource: src, mouseType: .leftMouseUp, mouseCursorPosition: p2, mouseButton: .left)?.post(tap: .cghidEventTap)
        return true

    case "scroll":
        let dy = Int32(clamping: dict["dy"] as? Int ?? -240)
        let dx = Int32(clamping: dict["dx"] as? Int ?? 0)
        CGEvent(scrollWheelEvent2Source: src, units: .pixel, wheelCount: 2, wheel1: dy, wheel2: dx, wheel3: 0)?.post(tap: .cghidEventTap)
        return true

    case "type":
        guard let text = dict["text"] as? String, !text.isEmpty else { return false }
        func press(_ code: CGKeyCode, _ units: [UniChar]) {
            for down in [true, false] {
                guard let ev = CGEvent(keyboardEventSource: src, virtualKey: code, keyDown: down) else { continue }
                ev.flags = []
                if !units.isEmpty { ev.keyboardSetUnicodeString(stringLength: units.count, unicodeString: units) }
                ev.post(tap: .cghidEventTap)
            }
            usleep(1500)
        }
        var chunk: [UniChar] = []
        for ch in text {
            let units = Array(String(ch).utf16)
            let special: CGKeyCode? = ch.isNewline ? 36 : ch == "\t" ? 48 : nil
            if !chunk.isEmpty && (special != nil || chunk.count + units.count > 16) {
                press(0, chunk)
                chunk = []
            }
            if let special { press(special, []) } else { chunk += units }
        }
        if !chunk.isEmpty { press(0, chunk) }
        return true

    case "key":
        guard let combo = dict["combo"] as? String, !combo.isEmpty else { return false }
        let parts = combo.lowercased().split(separator: "+").map(String.init)
        var flags: CGEventFlags = []
        var keyName = ""
        for p in parts {
            switch p {
            case "cmd", "command", "meta": flags.insert(.maskCommand)
            case "shift": flags.insert(.maskShift)
            case "alt", "opt", "option": flags.insert(.maskAlternate)
            case "ctrl", "control": flags.insert(.maskControl)
            default: keyName = p
            }
        }
        guard let code = keyCodeForName(keyName) else { return false }
        if let down = CGEvent(keyboardEventSource: src, virtualKey: code, keyDown: true) {
            down.flags = flags
            down.post(tap: .cghidEventTap)
        }
        if let up = CGEvent(keyboardEventSource: src, virtualKey: code, keyDown: false) {
            up.flags = flags
            up.post(tap: .cghidEventTap)
        }
        return true

    case "annotate":
        let kind = (dict["kind"] as? String) ?? "box"
        let x = CGFloat(dict["x"] as? Double ?? 0.5)
        let y = CGFloat(dict["y"] as? Double ?? 0.5)
        let w = CGFloat(dict["w"] as? Double ?? 0.14)
        let h = CGFloat(dict["h"] as? Double ?? 0.08)
        let text = (dict["text"] as? String) ?? ""
        GlideAnnotationOverlay.shared.add(kind: kind, x: x, y: y, w: w, h: h, text: text)
        return true

    default:
        return false
    }
}

/// Reads the controls of the app in front, and presses them.
private final class GlideScreen {
    static let shared = GlideScreen()
    private let lock = NSLock()
    private var known: [UInt64: AXUIElement] = [:]
    private var next: UInt64 = 1
    private var woken = Set<pid_t>()
    private static let controls: Set<String> = ["AXButton", "AXTextField", "AXTextArea", "AXLink", "AXCheckBox", "AXRadioButton", "AXPopUpButton", "AXMenuButton", "AXComboBox", "AXSlider", "AXMenuItem", "AXTab", "AXDisclosureTriangle", "AXSwitch", "AXRow", "AXCell", "AXIncrementor", "AXColorWell", "AXDockItem"]
    private static let wanted = [kAXRoleAttribute, kAXSubroleAttribute, kAXTitleAttribute, kAXDescriptionAttribute, kAXValueAttribute, kAXPositionAttribute, kAXSizeAttribute, kAXFocusedAttribute, kAXPlaceholderValueAttribute, kAXChildrenAttribute, kAXHelpAttribute]

    /// The app to work in: the one in front, or the one behind Vouy.
    func target() -> NSRunningApplication? {
        let me = ProcessInfo.processInfo.processIdentifier
        if let front = NSWorkspace.shared.frontmostApplication, front.processIdentifier != me { return front }
        let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? []
        for w in windows where w[kCGWindowLayer as String] as? Int == 0 {
            if let pid = w[kCGWindowOwnerPID as String] as? pid_t, pid != me, let app = NSRunningApplication(processIdentifier: pid), app.activationPolicy == .regular { return app }
        }
        return NSRunningApplication.runningApplications(withBundleIdentifier: "com.apple.finder").first
    }

    /// Keys and clicks must land in that app, not in Vouy.
    func makeReady() {
        let work = { GlideHUDController.shared.releaseKeys() }
        if Thread.isMainThread { work() } else { DispatchQueue.main.sync(execute: work) }
        let me = ProcessInfo.processInfo.processIdentifier
        guard NSWorkspace.shared.frontmostApplication?.processIdentifier == me, let app = target() else { return }
        app.activate(options: [])
        for _ in 0..<20 where NSWorkspace.shared.frontmostApplication?.processIdentifier == me { usleep(15_000) }
    }

    func press(_ handle: UInt64) -> Bool {
        lock.lock()
        let found = known[handle]
        lock.unlock()
        guard let el = found else { return false }
        AXUIElementSetMessagingTimeout(el, 0.5)
        var ref: CFTypeRef?
        AXUIElementCopyAttributeValue(el, kAXRoleAttribute as CFString, &ref)
        let role = ref as? String ?? ""
        // A text field needs a real click, which also places the caret.
        if ["AXTextField", "AXTextArea", "AXComboBox", "AXRow", "AXCell"].contains(role) { return false }
        var names: CFArray?
        guard AXUIElementCopyActionNames(el, &names) == .success, (names as? [String] ?? []).contains(kAXPressAction) else { return false }
        let done = AXUIElementPerformAction(el, kAXPressAction as CFString)
        // An opened menu holds the answer back until it closes.
        return done == .success || done == .cannotComplete
    }

    private struct Node {
        let el: AXUIElement
        let owner: Int?
        let depth: Int
    }

    func scene() -> [String: Any] {
        let asked = AXIsProcessTrustedWithOptions([kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String: true] as CFDictionary)
        guard asked else { return ["ok": false, "error": "accessibility"] }
        guard let app = target() else { return ["ok": true, "app": "", "title": "", "elements": []] }
        let pid = app.processIdentifier
        let root = AXUIElementCreateApplication(pid)
        AXUIElementSetMessagingTimeout(root, 0.4)
        if woken.insert(pid).inserted {
            // Electron and Chrome only describe their pages when asked to.
            AXUIElementSetAttributeValue(root, "AXManualAccessibility" as CFString, kCFBooleanTrue)
            let id = app.bundleIdentifier ?? ""
            if ["com.google.Chrome", "com.brave.Browser", "com.microsoft.edgemac", "company.thebrowser", "com.vivaldi", "com.operasoftware", "org.chromium"].contains(where: id.hasPrefix) {
                AXUIElementSetAttributeValue(root, "AXEnhancedUserInterface" as CFString, kCFBooleanTrue)
            }
        }
        func read(_ el: AXUIElement, _ key: String) -> CFTypeRef? {
            var ref: CFTypeRef?
            return AXUIElementCopyAttributeValue(el, key as CFString, &ref) == .success ? ref : nil
        }
        var starts: [AXUIElement] = []
        var title = ""
        var view = CGDisplayBounds(CGMainDisplayID())
        if let win = read(root, kAXFocusedWindowAttribute) ?? read(root, kAXMainWindowAttribute), CFGetTypeID(win) == AXUIElementGetTypeID() {
            let w = win as! AXUIElement
            title = read(w, kAXTitleAttribute) as? String ?? ""
            starts.append(w)
        }
        for child in read(root, kAXChildrenAttribute) as? [AXUIElement] ?? [] where read(child, kAXRoleAttribute) as? String == "AXMenu" { starts.append(child) }
        for screen in NSScreen.screens { view = view.union(CGDisplayBounds(screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? CGDirectDisplayID ?? CGMainDisplayID())) }

        struct Item { var role: String; var name: String; var value: String; var focused: Bool; var box: CGRect; var el: AXUIElement }
        var items: [Item] = []
        var texts = 0
        var queue = starts.map { Node(el: $0, owner: nil, depth: 0) }
        var at = 0
        let end = Date().addingTimeInterval(0.25)
        func string(_ v: Any) -> String { ((v as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines) }
        while at < queue.count, at < 2500, items.count < 220, Date() < end {
            let node = queue[at]
            at += 1
            var out: CFArray?
            guard AXUIElementCopyMultipleAttributeValues(node.el, Self.wanted as CFArray, AXCopyMultipleAttributeOptions(), &out) == .success, let v = out as? [Any], v.count == Self.wanted.count else { continue }
            var role = string(v[0])
            if string(v[1]) == "AXSecureTextField" { role = "AXSecureTextField" }
            var origin = CGPoint.zero, size = CGSize.zero
            let (pos, siz) = (v[5] as CFTypeRef, v[6] as CFTypeRef)
            if CFGetTypeID(pos) == AXValueGetTypeID() { AXValueGetValue(pos as! AXValue, .cgPoint, &origin) }
            if CFGetTypeID(siz) == AXValueGetTypeID() { AXValueGetValue(siz as! AXValue, .cgSize, &size) }
            let box = CGRect(origin: origin, size: size)
            let seen = box.width > 3 && box.height > 3 && view.contains(CGPoint(x: box.midX, y: box.midY))
            if node.depth > 0 && box.width > 0 && !view.intersects(box) { continue }
            var owner = node.owner
            let isControl = Self.controls.contains(role) || role == "AXSecureTextField"
            if isControl && seen {
                var name = [string(v[2]), string(v[3]), string(v[8]), string(v[10])].first { !$0.isEmpty } ?? ""
                var value = role == "AXSecureTextField" ? "" : string(v[4])
                if value.isEmpty, ["AXCheckBox", "AXRadioButton", "AXSwitch"].contains(role), let n = v[4] as? NSNumber { value = n.boolValue ? "on" : "off" }
                if name.isEmpty, role == "AXButton" || role == "AXLink" { name = value; value = "" }
                items.append(Item(role: role, name: String(name.prefix(90)), value: String(value.prefix(90)), focused: (v[7] as? NSNumber)?.boolValue ?? false, box: box, el: node.el))
                owner = items.count - 1
                if role == "AXTextArea" || role == "AXTextField" || role == "AXSecureTextField" { continue }
            } else if role == "AXStaticText" || role == "AXHeading" {
                let text = [string(v[4]), string(v[2]), string(v[3])].first { !$0.isEmpty } ?? ""
                if !text.isEmpty && seen {
                    if let o = owner {
                        if !items[o].name.contains(text) && items[o].name.count < 60 { items[o].name = String((items[o].name.isEmpty ? text : items[o].name + ", " + text).prefix(90)) }
                    } else if texts < 45 {
                        texts += 1
                        items.append(Item(role: "AXStaticText", name: String(text.prefix(90)), value: "", focused: false, box: box, el: node.el))
                    }
                }
                continue
            }
            var kids = v[9] as? [AXUIElement] ?? []
            if role == "AXTable" || role == "AXOutline" || role == "AXList", let rows = (read(node.el, kAXVisibleRowsAttribute) ?? read(node.el, kAXVisibleChildrenAttribute)) as? [AXUIElement], !rows.isEmpty { kids = rows }
            for kid in kids.prefix(120) { queue.append(Node(el: kid, owner: owner, depth: node.depth + 1)) }
        }
        // A cell that says the same as its row is one thing.
        items = items.filter { !$0.name.isEmpty || $0.role.contains("Text") }
        items.sort { a, b in abs(a.box.midY - b.box.midY) > 10 ? a.box.midY < b.box.midY : a.box.midX < b.box.midX }
        lock.lock()
        if known.count > 1500 { known = known.filter { $0.key + 700 > next } }
        var said = Set<String>()
        let list: [[String: Any]] = items.compactMap { item in
            if item.role == "AXCell" || item.role == "AXRow", !said.insert(item.name).inserted { return nil }
            let handle = next
            next += 1
            known[handle] = item.el
            return ["role": item.role, "name": item.name, "value": item.value, "focused": item.focused, "cx": Int(item.box.midX), "cy": Int(item.box.midY), "handle": handle]
        }
        lock.unlock()
        return ["ok": true, "app": app.localizedName ?? "", "title": title, "elements": list]
    }

    func hasApp(_ name: String) -> Bool {
        let want = name.lowercased()
        if NSWorkspace.shared.runningApplications.contains(where: { $0.activationPolicy == .regular && $0.localizedName?.lowercased() == want }) { return true }
        let home = NSHomeDirectory()
        for dir in ["/Applications", "/System/Applications", "/System/Applications/Utilities", "/Applications/Utilities", home + "/Applications", "/System/Library/CoreServices", "/System/Volumes/Preboot/Cryptexes/App/System/Applications"] {
            if (try? FileManager.default.contentsOfDirectory(atPath: dir))?.contains(where: { $0.lowercased() == want + ".app" }) == true { return true }
        }
        return false
    }
}

@_cdecl("vouy_glide_query")
public func vouyGlideQuery(_ what: UnsafePointer<CChar>?, _ name: UnsafePointer<CChar>?, _ buf: UnsafeMutablePointer<CChar>?, _ cap: Int) -> Int {
    guard let what, let buf, cap > 1 else { return 0 }
    var answer: [String: Any] = [:]
    switch String(cString: what) {
    case "scene": answer = GlideScreen.shared.scene()
    case "mouse":
        let at = CGEvent(source: nil)?.location ?? .zero
        answer = ["x": Double(at.x), "y": Double(at.y)]
    case "has_app": answer = ["ok": GlideScreen.shared.hasApp(name.map { String(cString: $0) } ?? "")]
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
    GlideHUDController.shared.setState(status: st, transcript: tr, flags: flags, level: level)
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
    if dict["op"] as? String == "activity" {
        GlideAnnotationOverlay.shared.point(x: nil, y: nil, label: dict["label"] as? String)
        return 1
    }
    if dict["op"] as? String == "capturing" {
        GlideAnnotationOverlay.shared.setCapturing(dict["on"] as? Bool ?? false)
        return 1
    }
    return execDesktopAction(dict) ? 1 : 0
}

@_cdecl("vouy_glide_clear_annotations")
public func vouyGlideClearAnnotations() {
    GlideAnnotationOverlay.shared.clear()
}
