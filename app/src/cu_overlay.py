#!/usr/bin/env python3
"""
Vouy Computer Use Screen Overlay (Linux Wayland/X11, Qt6 / PySide6).

Renders:
- A soft rounded arrow with a white edge and a label that says what Vouy is doing,
  with a smooth glide and click ripples.
- OpenAI Sky-style floating pill & glowing light-blue highlight/callout boxes to point
  out or explain things directly on screen for the user.
"""
import ctypes
import json
import math
import sys
import threading
import time

from PySide6 import QtCore, QtGui, QtWidgets


# Pure bright blue & light sky blue palette (NO dark navy, NO purple)
BLUE_PRIMARY = (47, 110, 245)      # #2f6ef5 — crisp vibrant blue matching custom cursor
BLUE_BRIGHT = (59, 130, 246)       # #3b82f6 — clean azure blue
BLUE_SKY = (96, 165, 250)          # #60a5fa — light blue
BLUE_ICE = (125, 211, 252)         # #7dd3fc — airy sky blue
BLUE_PALE = (186, 230, 253)        # #bae6fd — soft ice highlight
WHITE = (255, 255, 255)


class X11Cursor:
    """XFixes hides the desktop cursor for this connection only."""

    def __init__(self):
        self.display = None
        self.hidden = False
        if QtGui.QGuiApplication.platformName() != "xcb":
            return
        try:
            x11 = ctypes.CDLL("libX11.so.6")
            fixes = ctypes.CDLL("libXfixes.so.3")
        except OSError:
            return
        ptr, xid, cint = ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int
        x11.XOpenDisplay.argtypes, x11.XOpenDisplay.restype = [ctypes.c_char_p], ptr
        x11.XDefaultRootWindow.argtypes, x11.XDefaultRootWindow.restype = [ptr], xid
        x11.XCloseDisplay.argtypes = x11.XFlush.argtypes = [ptr]
        fixes.XFixesQueryVersion.argtypes = [ptr, ctypes.POINTER(cint), ctypes.POINTER(cint)]
        for fn in (fixes.XFixesHideCursor, fixes.XFixesShowCursor):
            fn.argtypes, fn.restype = [ptr, xid], None
        display = x11.XOpenDisplay(None)
        if not display:
            return
        major, minor = cint(), cint()
        if not fixes.XFixesQueryVersion(display, ctypes.byref(major), ctypes.byref(minor)) or major.value < 4:
            x11.XCloseDisplay(display)
            return
        self.x11, self.fixes, self.display = x11, fixes, display
        self.root = x11.XDefaultRootWindow(display)

    def set_hidden(self, hidden):
        if self.display and hidden != self.hidden:
            fn = self.fixes.XFixesHideCursor if hidden else self.fixes.XFixesShowCursor
            fn(self.display, self.root)
            self.x11.XFlush(self.display)
            self.hidden = hidden

    def close(self):
        if self.display:
            self.set_hidden(False)
            self.x11.XCloseDisplay(self.display)
            self.display = None


class ClickRipple:
    def __init__(self, x: float, y: float, strong: bool = False):
        self.x = x
        self.y = y
        self.t = 0.0
        self.duration = 0.52 if strong else 0.40
        self.strong = strong


class ScreenCallout:
    """Glowing blue/light-blue highlight box or pointer ring with a Sky-style pill label."""

    def __init__(self, x: float, y: float, w: float, h: float, label: str, ttl: float = 5.0):
        self.x = x
        self.y = y
        self.w = w
        self.h = h
        self.label = label
        self.created = time.monotonic()
        self.ttl = max(1.0, min(20.0, ttl))


class VouyOverlay(QtWidgets.QWidget):
    command_received = QtCore.Signal(dict)

    def __init__(self):
        super().__init__()
        self.setWindowTitle("Vouy Computer Use Overlay")
        flags = (
            QtCore.Qt.WindowType.FramelessWindowHint
            | QtCore.Qt.WindowType.WindowStaysOnTopHint
            | QtCore.Qt.WindowType.Tool
            | QtCore.Qt.WindowType.WindowTransparentForInput
            | QtCore.Qt.WindowType.WindowDoesNotAcceptFocus
        )
        self.setWindowFlags(flags)
        self.setAttribute(QtCore.Qt.WidgetAttribute.WA_TranslucentBackground, True)
        self.setAttribute(QtCore.Qt.WidgetAttribute.WA_TransparentForMouseEvents, True)
        self.setAttribute(QtCore.Qt.WidgetAttribute.WA_ShowWithoutActivating, True)
        self.setAttribute(QtCore.Qt.WidgetAttribute.WA_NoSystemBackground, True)

        screen = QtGui.QGuiApplication.primaryScreen()
        geo = screen.geometry() if screen else QtCore.QRect(0, 0, 1920, 1080)
        self.setGeometry(geo)
        self.screen_w = max(1, geo.width())
        self.screen_h = max(1, geo.height())

        self.active = False
        self.capturing = False
        self.alpha = 0.0
        self.target_alpha = 0.0
        self.cursor_x = self.screen_w * 0.84
        self.cursor_y = self.screen_h * 0.14
        self.target_x = self.cursor_x
        self.target_y = self.cursor_y
        self.vel_x = 0.0
        self.vel_y = 0.0
        self.cursor_visible = False
        self.system_cursor = X11Cursor()
        self.cursor_until = 0.0
        self.has_coords = False
        self.click_bounce = 0.0
        self.edge_pulse = 0.0
        self.status_text = "Vouy"
        self.ripples: list[ClickRipple] = []

        # Sky-style floating pill & on-screen callout / drag box
        self.pill_text = ""
        self.pill_until = 0.0
        self.callout: ScreenCallout | None = None
        self.drag_box: tuple[float, float, float, float, float] | None = None  # x1, y1, x2, y2, until

        self.last_action_at = 0.0
        self.idle_timeout = 10.0
        self.t0 = time.monotonic()
        self.last_frame = self.t0

        self.command_received.connect(self._apply_command)

        self.timer = QtCore.QTimer(self)
        self.timer.setInterval(24)  # Keep the glow smooth without repainting at 60 fps.
        self.timer.timeout.connect(self._tick)

    def _to_px(self, x, y):
        if x is None or y is None:
            return self.target_x, self.target_y
        fx = float(x)
        fy = float(y)
        if 0.0 <= fx <= 1.0 and 0.0 <= fy <= 1.0:
            return fx * self.screen_w, fy * self.screen_h
        return max(0.0, min(self.screen_w - 1.0, fx)), max(0.0, min(self.screen_h - 1.0, fy))

    def _to_size(self, w, h):
        fw = float(w or 0.0)
        fh = float(h or 0.0)
        if 0.0 < fw <= 1.0:
            fw *= self.screen_w
        if 0.0 < fh <= 1.0:
            fh *= self.screen_h
        return max(0.0, fw), max(0.0, fh)

    def _ensure_shown(self):
        if self.capturing:
            return
        screen = QtGui.QGuiApplication.primaryScreen()
        if screen:
            geo = screen.geometry()
            if geo.width() != self.screen_w or geo.height() != self.screen_h:
                self.screen_w = max(1, geo.width())
                self.screen_h = max(1, geo.height())
                self.setGeometry(geo)
        if not self.isVisible():
            self.showFullScreen()
            self.raise_()
        if not self.timer.isActive():
            self.last_frame = time.monotonic()
            self.timer.start()

    @QtCore.Slot(dict)
    def _apply_command(self, cmd: dict):
        op = str(cmd.get("op", "")).lower()
        now = time.monotonic()

        if op == "quit":
            QtWidgets.QApplication.quit()
            return

        if op == "capturing":
            # A picture of the screen is being taken, and this must not be in it.
            self.capturing = bool(cmd.get("on"))
            if self.capturing:
                self.timer.stop()
                self.hide()
            elif self.alpha > 0.004 or self.target_alpha > 0.0:
                self._ensure_shown()
            return

        if op == "hide":
            self.active = False
            self.cursor_until = 0.0
            self.system_cursor.set_hidden(False)
            self.target_alpha = 0.0
            self.pill_text = ""
            self.callout = None
            self.drag_box = None
            if self.isVisible() and not self.timer.isActive():
                self.last_frame = now
                self.timer.start()
            return

        self.active = True
        self.target_alpha = 1.0
        self.last_action_at = now
        self.idle_timeout = float(cmd.get("timeout", 12.0))
        if cmd.get("status"):
            self.status_text = str(cmd["status"])[:44]
        elif op == "show":
            self.status_text = "Vouy"

        if "x" in cmd and "y" in cmd:
            tx, ty = self._to_px(cmd["x"], cmd["y"])
            if not self.has_coords:
                self.cursor_x, self.cursor_y = tx, ty
                self.vel_x = self.vel_y = 0.0
            self.target_x, self.target_y = tx, ty
            self.has_coords = True
            self.cursor_visible = True
        elif not self.cursor_visible:
            self.cursor_x = self.screen_w * 0.84
            self.cursor_y = self.screen_h * 0.14
            self.target_x = self.cursor_x
            self.target_y = self.cursor_y
            self.cursor_visible = True

        pointer_action = op in ("move", "drag", "click", "double_click", "right_click", "middle_click") and "x" in cmd and "y" in cmd
        if pointer_action:
            self.cursor_until = now + 1.5

        if op in ("click", "double_click", "right_click", "middle_click"):
            self.ripples.append(ClickRipple(self.target_x, self.target_y, strong=(op == "double_click")))
            if op == "double_click":
                r2 = ClickRipple(self.target_x, self.target_y, strong=False)
                r2.t = -0.09
                self.ripples.append(r2)
            self.click_bounce = 1.0
            self.edge_pulse = 1.0
        elif op == "drag":
            x1, y1 = self._to_px(cmd.get("x"), cmd.get("y"))
            x2, y2 = self._to_px(cmd.get("to_x", cmd.get("x")), cmd.get("to_y", cmd.get("y")))
            self.drag_box = (x1, y1, x2, y2, now + 1.4)
            self.target_x, self.target_y = x2, y2
            self.edge_pulse = 0.9
        elif op == "pill":
            txt = str(cmd.get("text") or cmd.get("status") or "").strip()
            ttl = float(cmd.get("ttl", 5.5))
            if txt:
                self.pill_text = txt[:96]
                self.pill_until = now + max(1.0, min(20.0, ttl))
                self.idle_timeout = max(self.idle_timeout, ttl + 1.5)
            self.edge_pulse = max(self.edge_pulse, 0.78)
        elif op in ("callout", "highlight", "point"):
            cx, cy = self._to_px(cmd.get("x", 0.5), cmd.get("y", 0.5))
            bw, bh = self._to_size(cmd.get("w", cmd.get("width", 0)), cmd.get("h", cmd.get("height", 0)))
            label = str(cmd.get("text") or cmd.get("status") or "Look here").strip()[:72]
            ttl = float(cmd.get("ttl", 6.0))
            self.callout = ScreenCallout(cx, cy, bw, bh, label, ttl)
            self.target_x = cx + (bw * 0.5 if bw > 0 else 0.0)
            self.target_y = cy + (bh * 0.5 if bh > 0 else 0.0)
            self.has_coords = True
            self.cursor_visible = True
            self.ripples.append(ClickRipple(self.target_x, self.target_y, strong=True))
            self.idle_timeout = max(self.idle_timeout, ttl + 1.5)
            self.edge_pulse = 1.0
        elif op in ("move", "type", "key", "scroll", "focus", "browser", "screenshot", "read", "open_app", "open_url"):
            self.edge_pulse = max(self.edge_pulse, 0.72)

        self._ensure_shown()
        if pointer_action:
            self.system_cursor.set_hidden(True)
        self.update()

    def _tick(self):
        now = time.monotonic()
        dt = max(0.001, min(0.05, now - self.last_frame))
        self.last_frame = now
        if now >= self.cursor_until:
            self.system_cursor.set_hidden(False)

        if self.pill_text and now > self.pill_until:
            self.pill_text = ""
        if self.callout and (now - self.callout.created) > self.callout.ttl:
            self.callout = None
        if self.drag_box and now > self.drag_box[4]:
            self.drag_box = None

        if self.active and self.last_action_at > 0 and (now - self.last_action_at) > self.idle_timeout:
            self.active = False
            self.target_alpha = 0.0

        # Smooth alpha fade in/out
        rate = 6.0 if self.target_alpha > self.alpha else 3.4
        self.alpha += (self.target_alpha - self.alpha) * min(1.0, dt * rate)
        if abs(self.alpha - self.target_alpha) < 0.005:
            self.alpha = self.target_alpha

        # Snappy spring glide for the custom rounded blue cursor
        if self.cursor_visible:
            k = 300.0
            c = 34.6  # Critically damped, so it never overshoots.
            ax = (self.target_x - self.cursor_x) * k - self.vel_x * c
            ay = (self.target_y - self.cursor_y) * k - self.vel_y * c
            self.vel_x += ax * dt
            self.vel_y += ay * dt
            self.cursor_x += self.vel_x * dt
            self.cursor_y += self.vel_y * dt

        self.click_bounce = max(0.0, self.click_bounce - dt * 4.5)
        self.edge_pulse = max(0.0, self.edge_pulse - dt * 2.0)

        alive = []
        for r in self.ripples:
            r.t += dt
            if r.t < r.duration:
                alive.append(r)
        self.ripples = alive

        if self.alpha <= 0.004 and self.target_alpha == 0.0 and not self.ripples:
            self.timer.stop()
            self.hide()
            return

        self.update()

    def _draw_rounded_blue_cursor(self, p: QtGui.QPainter, a: float):
        """A soft rounded arrow with a white edge. Its tip is at (0, 0)."""
        arrow = QtGui.QPolygonF([QtCore.QPointF(*at) for at in ((5.5, 5.5), (22.0, 11.5), (14.5, 14.5), (11.5, 22.0))])
        for color, width in ((WHITE, 13.0), (BLUE_PRIMARY, 7.5)):
            tint = QtGui.QColor(*color)
            pen = QtGui.QPen(tint, width)
            pen.setJoinStyle(QtCore.Qt.PenJoinStyle.RoundJoin)
            p.setOpacity(a)
            p.setPen(pen)
            p.setBrush(tint)
            p.drawPolygon(arrow)
        p.setOpacity(1.0)

    def paintEvent(self, _event):
        if self.alpha <= 0.004:
            return
        p = QtGui.QPainter(self)
        p.setRenderHint(QtGui.QPainter.RenderHint.Antialiasing, True)
        p.setRenderHint(QtGui.QPainter.RenderHint.TextAntialiasing, True)

        w = float(self.width())
        h = float(self.height())
        t = time.monotonic() - self.t0
        a = self.alpha

        # 2. Optional drag selection highlight box
        if self.drag_box:
            x1, y1, x2, y2, _ = self.drag_box
            rx = min(x1, x2)
            ry = min(y1, y2)
            rw = max(8.0, abs(x2 - x1))
            rh = max(8.0, abs(y2 - y1))
            rect = QtCore.QRectF(rx, ry, rw, rh)
            p.setPen(QtGui.QPen(QtGui.QColor(*BLUE_PRIMARY, int(215 * a)), 2.0))
            p.setBrush(QtGui.QColor(*BLUE_ICE, int(44 * a)))
            p.drawRoundedRect(rect, 8.0, 8.0)

        # 3. OpenAI Sky-style on-screen callout / highlight region
        if self.callout:
            c = self.callout
            age = time.monotonic() - c.created
            ca = a * min(1.0, age * 6.0) * min(1.0, max(0.0, (c.ttl - age) * 3.0))
            if ca > 0.02:
                if c.w > 4.0 and c.h > 4.0:
                    box = QtCore.QRectF(c.x, c.y, c.w, c.h)
                    p.setPen(QtGui.QPen(QtGui.QColor(*BLUE_PRIMARY, int(235 * ca)), 2.4))
                    p.setBrush(QtGui.QColor(*BLUE_ICE, int(36 * ca)))
                    p.drawRoundedRect(box, 10.0, 10.0)
                    anchor_x = c.x + c.w * 0.5
                    anchor_y = max(44.0, c.y - 12.0)
                else:
                    ring_r = 18.0 + math.sin(t * 5.0) * 4.0
                    p.setPen(QtGui.QPen(QtGui.QColor(*BLUE_PRIMARY, int(230 * ca)), 2.4))
                    p.setBrush(QtGui.QColor(*BLUE_ICE, int(42 * ca)))
                    p.drawEllipse(QtCore.QPointF(c.x, c.y), ring_r, ring_r)
                    anchor_x = c.x
                    anchor_y = max(44.0, c.y - 28.0)

                if c.label:
                    self._draw_sky_pill(p, anchor_x, anchor_y, c.label, ca, w)

        # 4. OpenAI Sky-style floating top-center status / prompt pill
        if self.pill_text:
            rem = self.pill_until - time.monotonic()
            pa = a * min(1.0, max(0.0, rem * 3.0))
            if pa > 0.02:
                self._draw_sky_pill(p, w * 0.5, 36.0, self.pill_text, pa, w)

        # 5. Click ripple rings (bright sky blue)
        for r in self.ripples:
            if r.t < 0:
                continue
            k = min(1.0, r.t / r.duration)
            eased = 1.0 - (1.0 - k) ** 3
            radius = 5.0 + eased * (40.0 if r.strong else 30.0)
            ra = int((1.0 - k) * 215 * a)
            if ra > 2:
                rp = QtGui.QPen(QtGui.QColor(*BLUE_SKY, ra))
                rp.setWidthF(2.5 * (1.0 - k * 0.5))
                p.setPen(rp)
                p.setBrush(QtGui.QColor(*BLUE_ICE, int(ra * 0.22)))
                p.drawEllipse(QtCore.QPointF(r.x, r.y), radius, radius)

        # 6. The pointer, with a label of what it is doing
        if self.cursor_visible:
            cx = self.cursor_x
            cy = self.cursor_y
            scale = 1.0 - 0.15 * math.sin(self.click_bounce * math.pi)

            p.save()
            p.translate(cx, cy)
            p.scale(scale, scale)
            if self.system_cursor.hidden:
                self._draw_rounded_blue_cursor(p, a)
            elif self.has_coords:
                # Wayland cannot hide another client's pointer; use a marker rather than a second arrow.
                p.setPen(QtGui.QPen(QtGui.QColor(*BLUE_PRIMARY, int(235 * a)), 2.))
                p.setBrush(QtCore.Qt.BrushStyle.NoBrush)
                p.drawEllipse(QtCore.QPointF(0., 0.), 10., 10.)

            label = self.status_text or "Vouy"
            font = QtGui.QFont("Geist")
            font.setPixelSize(12)
            font.setWeight(QtGui.QFont.Weight.DemiBold)
            fm = QtGui.QFontMetricsF(font)
            bh = 24.0
            bw = fm.horizontalAdvance(label) + 24.0
            bx = 26.0
            by = 24.0
            if cx + bx + bw > w - 8:
                bx = -(bw + 4.0)
            if cy + by + bh > h - 8:
                by = -(bh + 8.0)
            p.setPen(QtCore.Qt.PenStyle.NoPen)
            p.setBrush(QtGui.QColor(*BLUE_PRIMARY, int(255 * a)))
            p.drawRoundedRect(QtCore.QRectF(bx, by, bw, bh), bh / 2.0, bh / 2.0)
            p.setFont(font)
            p.setPen(QtGui.QColor(*WHITE, int(255 * a)))
            p.drawText(QtCore.QRectF(bx + 12.0, by, bw - 20.0, bh), QtCore.Qt.AlignmentFlag.AlignVCenter | QtCore.Qt.AlignmentFlag.AlignLeft, label)
            p.restore()

    def _draw_sky_pill(self, p: QtGui.QPainter, cx: float, cy: float, text: str, a: float, screen_w: float):
        """Clean frosted white & light-blue Sky-style floating pill."""
        font = QtGui.QFont("Geist", 10)
        font.setWeight(QtGui.QFont.Weight.Medium)
        p.setFont(font)
        fm = QtGui.QFontMetricsF(font)
        tw = fm.horizontalAdvance(text)
        th = fm.height()
        bw = tw + 36.0
        bh = th + 14.0
        px = max(16.0, min(screen_w - bw - 16.0, cx - bw * 0.5))
        py = max(16.0, cy - bh * 0.5)
        rect = QtCore.QRectF(px, py, bw, bh)

        # Subtle sky-blue shadow halo
        p.setPen(QtCore.Qt.PenStyle.NoPen)
        p.setBrush(QtGui.QColor(*BLUE_SKY, int(45 * a)))
        p.drawRoundedRect(rect.adjusted(-3.0, -2.0, 3.0, 4.0), (bh + 6.0) / 2.0, (bh + 6.0) / 2.0)

        # Frosted crisp white pill with light-blue rim
        p.setPen(QtGui.QPen(QtGui.QColor(*BLUE_SKY, int(210 * a)), 1.25))
        p.setBrush(QtGui.QColor(248, 252, 255, int(244 * a)))
        p.drawRoundedRect(rect, bh / 2.0, bh / 2.0)

        # Bright blue indicator dot on left
        p.setPen(QtCore.Qt.PenStyle.NoPen)
        p.setBrush(QtGui.QColor(*BLUE_PRIMARY, int(255 * a)))
        p.drawEllipse(QtCore.QPointF(px + 15.0, py + bh * 0.5), 4.0, 4.0)

        # Crisp dark-slate text
        p.setPen(QtGui.QColor(15, 23, 42, int(245 * a)))
        text_rect = QtCore.QRectF(px + 25.0, py, bw - 34.0, bh)
        p.drawText(text_rect, QtCore.Qt.AlignmentFlag.AlignVCenter | QtCore.Qt.AlignmentFlag.AlignLeft, text)


def main():
    app = QtWidgets.QApplication(sys.argv)
    app.setQuitOnLastWindowClosed(False)
    overlay = VouyOverlay()
    app.aboutToQuit.connect(overlay.system_cursor.close)

    def reader():
        for raw in sys.stdin:
            line = raw.strip()
            if not line:
                continue
            try:
                cmd = json.loads(line)
                if isinstance(cmd, dict):
                    overlay.command_received.emit(cmd)
            except Exception:
                continue
        overlay.command_received.emit({"op": "quit"})

    th = threading.Thread(target=reader, daemon=True)
    th.start()
    sys.exit(app.exec())


if __name__ == "__main__":
    main()
