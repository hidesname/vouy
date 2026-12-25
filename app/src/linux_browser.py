#!/usr/bin/env python3
"""The page behind the Linux browser panel: Chromium, through PySide6 QtWebEngine.

Vouy talks to it in JSON lines over stdin and stdout. A page's pixels go through
a file in shared memory, one frame at a time: the next one is taken once Vouy
says it read the last. A page that moves runs at up to 60 frames a second, and
a still one costs next to nothing.
"""
import base64
import hashlib
import html
import json
import os
import shutil
import signal
import sys
import tempfile
import threading
import time
from pathlib import Path

from PySide6 import QtCore, QtGui, QtWidgets
from PySide6.QtWebEngineCore import QWebEnginePage, QWebEngineProfile, QWebEngineScript, QWebEngineSettings
from PySide6.QtWebEngineWidgets import QWebEngineView

Qt = QtCore.Qt
HERE = Path(__file__).resolve().parent
PICKED = "__vouy_inspected__"
FAST, CALM, STILL = 16, 60, 250

KEYS = {
    "enter": Qt.Key.Key_Return, "backspace": Qt.Key.Key_Backspace, "delete": Qt.Key.Key_Delete,
    "tab": Qt.Key.Key_Tab, "escape": Qt.Key.Key_Escape, "left": Qt.Key.Key_Left, "right": Qt.Key.Key_Right,
    "up": Qt.Key.Key_Up, "down": Qt.Key.Key_Down, "space": Qt.Key.Key_Space, "home": Qt.Key.Key_Home,
    "end": Qt.Key.Key_End, "pageup": Qt.Key.Key_PageUp, "pagedown": Qt.Key.Key_PageDown, "insert": Qt.Key.Key_Insert,
    **{f"f{n}": Qt.Key(Qt.Key.Key_F1.value + n - 1) for n in range(1, 13)},
}
BUTTONS = {"left": Qt.MouseButton.LeftButton, "right": Qt.MouseButton.RightButton, "middle": Qt.MouseButton.MiddleButton}
CURSORS = {
    Qt.CursorShape.PointingHandCursor: "hand", Qt.CursorShape.IBeamCursor: "text", Qt.CursorShape.CrossCursor: "cross",
    Qt.CursorShape.OpenHandCursor: "grab", Qt.CursorShape.ClosedHandCursor: "grabbing",
    Qt.CursorShape.SizeHorCursor: "ew", Qt.CursorShape.SplitHCursor: "ew", Qt.CursorShape.SizeVerCursor: "ns",
    Qt.CursorShape.SplitVCursor: "ns", Qt.CursorShape.ForbiddenCursor: "no",
}


def script(name):
    return (HERE / name).read_text(encoding="utf-8")


class Page(QWebEnginePage):
    def __init__(self, profile, on_console, parent=None):
        super().__init__(profile, parent)
        self._on_console = on_console

    def javaScriptConsoleMessage(self, level, message, line, source):
        levels = QWebEnginePage.JavaScriptConsoleMessageLevel
        name = {levels.WarningMessageLevel: "warn", levels.ErrorMessageLevel: "error"}.get(level, "log")
        where = f" ({Path(source).name}:{line})" if source and line else ""
        self._on_console(name, message, where)

    def createWindow(self, _kind):
        return self


def setup(view):
    a = QWebEngineSettings.WebAttribute
    s = view.settings()
    s.setAttribute(a.LocalContentCanAccessRemoteUrls, True)
    s.setAttribute(a.LocalContentCanAccessFileUrls, True)
    s.setAttribute(a.WebGLEnabled, True)
    s.setAttribute(a.ScrollAnimatorEnabled, True)
    s.setAttribute(a.ShowScrollBars, False)
    view.setAttribute(Qt.WidgetAttribute.WA_DontShowOnScreen, True)


class Browser(QtCore.QObject):
    command = QtCore.Signal(dict)

    def __init__(self, keep):
        super().__init__()
        self.visible, self.loading, self.inspect = True, False, False
        self.logs, self.errors, self.dom, self.url = [], 0, "", ""
        self.held = Qt.MouseButton.NoButton
        self.always = False
        self.seq, self.waiting, self.sent_at, self.last = 0, False, 0.0, None
        self.lively = 0.0
        self.wheel = [0.0, 0.0]
        shm = "/dev/shm" if os.access("/dev/shm", os.W_OK) else None
        self.dir = Path(tempfile.mkdtemp(prefix="vouy-page-", dir=shm))
        self.frame = self.dir / "frame"

        if keep:
            self.profile = QWebEngineProfile("vouy", self)
            self.profile.setPersistentStoragePath(str(Path(keep) / "data"))
            self.profile.setCachePath(str(Path(keep) / "cache"))
        else:
            self.profile = QWebEngineProfile(self)
        page_script = QWebEngineScript()
        page_script.setSourceCode(script("preview_page.js"))
        page_script.setInjectionPoint(QWebEngineScript.InjectionPoint.DocumentCreation)
        page_script.setWorldId(QWebEngineScript.ScriptWorldId.MainWorld)
        self.profile.scripts().insert(page_script)

        self.view = QWebEngineView()
        self.page = Page(self.profile, self.on_console, self.view)
        self.view.setPage(self.page)
        setup(self.view)
        self.view.resize(640, 560)
        self.view.show()
        self.view.loadStarted.connect(self.on_start)
        self.view.loadFinished.connect(self.on_finish)
        self.view.urlChanged.connect(self.on_url)
        self.command.connect(self.handle)
        self.watched = set()
        self.watch(self.view)

        self.clock = QtCore.QTimer(self, timerType=Qt.TimerType.PreciseTimer)
        self.clock.timeout.connect(self.tick)
        self.clock.start(FAST)
        self.saying = QtCore.QTimer(self, singleShot=True, interval=40)
        self.saying.timeout.connect(self.say_state)
        self.reading = QtCore.QTimer(self, singleShot=True, interval=300)
        self.reading.timeout.connect(self.read_dom)

    def emit(self, what):
        try:
            sys.stdout.write(json.dumps(what) + "\n")
            sys.stdout.flush()
        except (BrokenPipeError, ValueError):
            QtWidgets.QApplication.quit()

    def changed(self):
        if not self.saying.isActive():
            self.saying.start()

    def say_state(self):
        history = self.view.history()
        self.emit({
            "event": "state", "url": self.view.url().toString() or self.url, "can_back": history.canGoBack(),
            "can_forward": history.canGoForward(), "loading": self.loading, "errors": self.errors,
            "console": self.logs[-80:], "dom": self.dom,
        })

    def on_console(self, level, message, where):
        if message.startswith(PICKED):
            if self.inspect:
                self.inspect = False
                self.emit({"event": "inspected", "value": message[len(PICKED):]})
            return
        self.logs = self.logs[-199:] + [f"[{level}] {message}{where}"[:500]]
        self.errors += level == "error"
        self.changed()

    def on_start(self):
        self.loading = True
        self.wake(3)
        self.changed()

    def on_finish(self, _ok):
        self.loading = False
        self.wake(2)
        self.read_dom()
        if self.inspect:
            self.page.runJavaScript("window.__vouySetInspect(true)")
        self.changed()

    def on_url(self, url):
        if url.toString() not in ("", "about:blank"):
            self.url = url.toString()
        self.changed()

    def read_dom(self):
        def done(value):
            if isinstance(value, str):
                self.dom = value
                self.changed()
        self.page.runJavaScript(script("preview_dom.js"), done)

    def eventFilter(self, target, event):
        kind = event.type()
        if kind in (QtCore.QEvent.Type.Paint, QtCore.QEvent.Type.UpdateRequest):
            self.wake(0.15)
        elif kind == QtCore.QEvent.Type.CursorChange and isinstance(target, QtWidgets.QWidget):
            self.emit({"event": "cursor", "value": CURSORS.get(target.cursor().shape(), "")})
        elif kind == QtCore.QEvent.Type.ChildAdded:
            QtCore.QTimer.singleShot(0, lambda: self.watch(self.view))
        return False

    def watch(self, widget):
        """Follows the widgets that draw a page. Watching the whole app crashes
        in Qt's private objects."""
        for w in [widget, *widget.findChildren(QtWidgets.QWidget)]:
            if id(w) not in self.watched:
                self.watched.add(id(w))
                w.installEventFilter(self)

    def wake(self, seconds):
        self.lively = max(self.lively, time.monotonic() + seconds)
        if self.clock.interval() != FAST:
            self.clock.start(FAST)

    def popups(self):
        """Lists the page opened over itself, such as a select's choices."""
        found = [w for w in QtWidgets.QApplication.topLevelWidgets() if w is not self.view and w.isVisible() and w.width() > 1]
        for w in found:
            if not w.testAttribute(Qt.WidgetAttribute.WA_DontShowOnScreen):
                w.hide()
                w.setAttribute(Qt.WidgetAttribute.WA_DontShowOnScreen, True)
                w.show()
        return found

    def picture(self):
        shot = self.view.grab().toImage()
        over = self.popups()
        if over:
            painter = QtGui.QPainter(shot)
            home = self.view.mapToGlobal(QtCore.QPoint(0, 0))
            for popup in over:
                painter.drawPixmap(popup.mapToGlobal(QtCore.QPoint(0, 0)) - home, popup.grab())
            painter.end()
        return shot.convertToFormat(QtGui.QImage.Format.Format_ARGB32_Premultiplied)

    def tick(self):
        now = time.monotonic()
        if self.waiting and now - self.sent_at < 1:
            return
        if not self.visible:
            self.clock.start(STILL)
            return
        shot = self.picture()
        if shot.isNull():
            return
        pixels = bytes(shot.constBits())
        if pixels == self.last:
            pace = FAST if self.always or now < self.lively else CALM if now < self.lively + 2 else STILL
            if self.clock.interval() != pace:
                self.clock.start(pace)
            return
        self.last = pixels
        self.wake(0.4)
        self.frame.write_bytes(pixels)
        self.seq += 1
        self.waiting, self.sent_at = True, now
        self.emit({"event": "frame", "path": str(self.frame), "seq": self.seq, "w": shot.width(), "h": shot.height(), "stride": shot.bytesPerLine()})

    def target(self, x, y):
        """What is under a point of the page, and where in it."""
        spot = self.view.mapToGlobal(QtCore.QPoint(round(x), round(y)))
        for popup in reversed(self.popups()):
            if popup.rect().contains(popup.mapFromGlobal(spot)):
                return popup.focusProxy() or popup.childAt(popup.mapFromGlobal(spot)) or popup, spot
        return self.view.focusProxy() or self.view, spot

    def modifiers(self, cmd):
        m = Qt.KeyboardModifier
        out = m.NoModifier
        for name, value in (("ctrl", m.ControlModifier), ("shift", m.ShiftModifier), ("alt", m.AltModifier)):
            if cmd.get(name):
                out |= value
        return out

    def mouse(self, cmd):
        kind = QtCore.QEvent.Type
        phase = cmd.get("phase")
        button = BUTTONS.get(cmd.get("button"), Qt.MouseButton.LeftButton)
        what = kind.MouseMove
        if phase == "down":
            what = kind.MouseButtonDblClick if cmd.get("count") == 2 else kind.MouseButtonPress
            self.held = button
        elif phase == "up":
            what, self.held = kind.MouseButtonRelease, Qt.MouseButton.NoButton
        elif not cmd.get("held"):
            self.held = Qt.MouseButton.NoButton
        widget, spot = self.target(float(cmd["x"]), float(cmd["y"]))
        local = QtCore.QPointF(widget.mapFromGlobal(spot))
        event = QtGui.QMouseEvent(what, local, QtCore.QPointF(spot), Qt.MouseButton.NoButton if what == kind.MouseMove else button, self.held, self.modifiers(cmd))
        QtWidgets.QApplication.sendEvent(widget, event)
        self.wake(0.6 if phase != "move" else 0.2)
        if phase == "up":
            self.reading.start()

    def scroll(self, cmd):
        widget, spot = self.target(float(cmd["x"]), float(cmd["y"]))
        self.wheel[0] += float(cmd["dx"]) * 2
        self.wheel[1] += float(cmd["dy"]) * 2
        step = QtCore.QPoint(int(self.wheel[0]), int(self.wheel[1]))
        self.wheel[0] -= step.x()
        self.wheel[1] -= step.y()
        if step.isNull():
            return
        event = QtGui.QWheelEvent(QtCore.QPointF(widget.mapFromGlobal(spot)), QtCore.QPointF(spot), QtCore.QPoint(), step, Qt.MouseButton.NoButton, self.modifiers(cmd), Qt.ScrollPhase.NoScrollPhase, False)
        QtWidgets.QApplication.sendEvent(widget, event)
        self.wake(0.6)

    def key(self, cmd):
        name, text, mods = str(cmd.get("key", "")), str(cmd.get("text") or ""), self.modifiers(cmd)
        if cmd.get("ctrl") and not cmd.get("alt") and name in ("c", "x"):
            if self.page.hasSelection():
                self.emit({"event": "copy", "value": self.page.selectedText()})
        code = KEYS.get(name)
        if code is None:
            code = Qt.Key(ord(name.upper())) if len(name) == 1 and ord(name.upper()) < 0x10000 and name.isascii() else Qt.Key.Key_unknown
        if name == "enter":
            text = "\r"
        elif name == "space" and not text:
            text = " "
        if cmd.get("ctrl"):
            text = ""
        popups = self.popups()
        widget = (popups[-1].focusProxy() or popups[-1]) if popups else (self.view.focusProxy() or self.view)
        for kind in (QtCore.QEvent.Type.KeyPress, QtCore.QEvent.Type.KeyRelease):
            QtWidgets.QApplication.sendEvent(widget, QtGui.QKeyEvent(kind, code, mods, text))
        self.wake(0.6)
        self.reading.start()

    def paste(self, text):
        self.page.runJavaScript(f"document.execCommand('insertText', false, {json.dumps(text)})")
        self.wake(0.6)

    def play(self, raw):
        url = QtCore.QUrl(raw)
        local = url.isLocalFile()
        if not url.isValid() or url.scheme() not in ("file", "https", "http") or local == bool(url.host()):
            return
        self.view.settings().setAttribute(QWebEngineSettings.WebAttribute.PlaybackRequiresUserGesture, False)
        self.url, self.always = raw, True
        source = html.escape(bytes(url.toEncoded()).decode("ascii"), quote=True)
        code = """const video = document.querySelector('video');
        function unavailable() {
            video.hidden = true;
            document.querySelector('p').hidden = false;
        }
        video.addEventListener('error', unavailable);
        if (video.error) unavailable();"""
        digest = base64.b64encode(hashlib.sha256(code.encode()).digest()).decode("ascii")
        # Only the video is loaded. A URL returning HTML never becomes a page.
        document = f"""<!doctype html><meta charset=utf-8>
          <meta http-equiv=Content-Security-Policy content="default-src 'none'; media-src {'file:' if local else 'https: http:'}; style-src 'unsafe-inline'; script-src 'sha256-{digest}'">
          <style>html,body,video{{margin:0;width:100%;height:100%;background:#121212}}
          p{{margin:0;padding:24px;color:#eee;font:16px sans-serif}}</style>
          <video controls autoplay playsinline src="{source}"></video>
          <p hidden>This video couldn’t play here. Try opening it externally.</p>
          <script>{code}</script>"""
        self.page.setHtml(document, QtCore.QUrl.fromLocalFile(str(Path(url.toLocalFile()).parent) + "/") if local else QtCore.QUrl())

    @QtCore.Slot(dict)
    def handle(self, cmd):
        op = cmd.get("op")
        if op == "ack":
            self.waiting = False
        elif op == "mouse":
            self.mouse(cmd)
        elif op == "scroll":
            self.scroll(cmd)
        elif op == "key":
            self.key(cmd)
        elif op == "paste":
            self.paste(str(cmd.get("text", "")))
        elif op == "load":
            url = str(cmd.get("url", "")).strip()
            if url.lower().startswith(("http://", "https://", "file://", "data:text/html")):
                self.url = url
                self.view.setUrl(QtCore.QUrl(url))
        elif op == "video":
            self.play(str(cmd.get("url", "")))
        elif op in ("reload", "back", "forward"):
            getattr(self.view, op)()
        elif op == "resize":
            self.visible = bool(cmd.get("visible", True))
            self.view.resize(max(1, min(4000, int(cmd["w"]))), max(1, min(3000, int(cmd["h"]))))
            if self.visible:
                self.wake(0.5)
        elif op == "console_clear":
            self.logs, self.errors = [], 0
            self.changed()
        elif op == "set_inspect":
            self.inspect = bool(cmd.get("enabled"))
            self.page.runJavaScript(f"window.__vouySetInspect({json.dumps(self.inspect)})")
        elif op == "snapshot":
            path = Path(str(cmd["path"]))
            part = path.with_suffix(".part")
            ok = self.view.grab().save(str(part), "PNG")
            if ok:
                os.replace(part, path)
            self.emit({"event": "snapshot", "path": str(path), "ok": ok})
        elif op == "refresh_dom":
            self.read_dom()
        elif op == "quit":
            QtWidgets.QApplication.quit()

    def close(self):
        shutil.rmtree(self.dir, ignore_errors=True)


def audit(app, url, width, height, wait, png):
    """Opens a page out of sight, and prints how it looks at one size."""
    errors = []
    view = QWebEngineView()
    page = Page(QWebEngineProfile(app), lambda level, text, where: errors.append((text + where)[:500]) if level == "error" and len(errors) < 20 else None, view)
    view.setPage(page)
    setup(view)
    view.resize(width, height)
    view.show()

    def finish(report):
        report.update(width=width, height=height, consoleErrors=errors, consoleErrorCount=len(errors))
        report["snapshotOk"] = "error" not in report and view.grab().save(png, "PNG")
        print(json.dumps(report), flush=True)
        app.quit()

    def loaded(ok):
        if not ok:
            finish({"error": "The page did not load"})
            return
        QtCore.QTimer.singleShot(wait, lambda: page.runJavaScript(script("preview_audit.js"), lambda v: finish(json.loads(v) if v else {"error": "The page did not answer"})))

    view.loadFinished.connect(loaded)
    view.setUrl(QtCore.QUrl(url))
    QtCore.QTimer.singleShot(wait + 9000, app.quit)
    return app.exec()


def main():
    app = QtWidgets.QApplication(sys.argv[:1])
    app.setQuitOnLastWindowClosed(False)
    signal.signal(signal.SIGTERM, lambda *_: app.quit())
    if len(sys.argv) > 1 and sys.argv[1] == "--audit":
        url, width, height, wait, png = sys.argv[2:7]
        sys.exit(audit(app, url, int(width), int(height), int(wait), png))
    browser = Browser(sys.argv[1] if len(sys.argv) > 1 else "")

    def reader():
        for line in sys.stdin:
            try:
                cmd = json.loads(line)
            except ValueError:
                continue
            if isinstance(cmd, dict):
                browser.command.emit(cmd)
        browser.command.emit({"op": "quit"})

    threading.Thread(target=reader, daemon=True).start()
    app.exec()
    browser.close()
    os._exit(0)


if __name__ == "__main__":
    main()
