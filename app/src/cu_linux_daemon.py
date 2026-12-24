#!/usr/bin/env python3
"""
Vouy Linux Computer Use Daemon (Wayland + X11, KDE Plasma / GNOME / Hyprland / Sway).

Persistent JSON-lines stdin/stdout worker that provides:
- Wayland native input injection via org.freedesktop.portal.RemoteDesktop + ScreenCast
  (with persisted restore_token so permission is approved once), falling back to
  ydotool / wtype / xdotool when available.
- Full window management across ALL apps (Firefox, Chrome, KDE, Electron, terminals)
  via KWin Plasma 6 D-Bus scripting, Hyprland hyprctl, Sway swaymsg, or X11 wmctrl/xdotool.
- Fast AT-SPI2 UI accessibility reading & click_text across Firefox, Chrome, KDE, GTK.
- Fast downscaled JPEG screenshots via spectacle / grim / gnome-screenshot + PIL.
- Clipboard read/write via wl-copy / wl-paste / xclip.
- High-speed browser shortcuts (Firefox, Chrome, Chromium, Brave) + optional CDP tab inspection.
- Atomic multi-action batch execution in one call.
"""
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request

HOME = os.path.expanduser("~")
VOUY_DIR = os.path.join(HOME, ".vouy")
CACHE_SCREEN = os.path.join(VOUY_DIR, "cache", "screen")
TOKEN_FILE = os.path.join(VOUY_DIR, "cu_portal_token")
os.makedirs(CACHE_SCREEN, exist_ok=True)

# X11 keysyms for common named keys (used by RemoteDesktop.NotifyKeyboardKeysym)
KEYSYMS = {
    "return": 0xFF0D, "enter": 0xFF0D, "kp_enter": 0xFF8D,
    "tab": 0xFF09, "iso_left_tab": 0xFE20,
    "escape": 0xFF1B, "esc": 0xFF1B,
    "backspace": 0xFF08, "delete": 0xFFFF, "del": 0xFFFF,
    "space": 0x0020,
    "left": 0xFF51, "up": 0xFF52, "right": 0xFF53, "down": 0xFF54,
    "home": 0xFF50, "end": 0xFF57, "page_up": 0xFF55, "pageup": 0xFF55,
    "page_down": 0xFF56, "pagedown": 0xFF56,
    "insert": 0xFF63,
    "ctrl": 0xFFE3, "control": 0xFFE3, "control_l": 0xFFE3,
    "shift": 0xFFE1, "shift_l": 0xFFE1,
    "alt": 0xFFE9, "alt_l": 0xFFE9,
    "super": 0xFFEB, "meta": 0xFFEB, "cmd": 0xFFEB, "win": 0xFFEB, "super_l": 0xFFEB,
    "f1": 0xFFBE, "f2": 0xFFBF, "f3": 0xFFC0, "f4": 0xFFC1,
    "f5": 0xFFC2, "f6": 0xFFC3, "f7": 0xFFC4, "f8": 0xFFC5,
    "f9": 0xFFC6, "f10": 0xFFC7, "f11": 0xFFC8, "f12": 0xFFC9,
    "plus": 0x002B, "minus": 0x002D, "equal": 0x003D, "slash": 0x002F,
}

# Linux input-event-codes.h mouse button constants
BTN_LEFT = 272
BTN_RIGHT = 273
BTN_MIDDLE = 274


def has_bin(name: str) -> bool:
    return shutil.which(name) is not None


def detect_screen_size() -> tuple[int, int]:
    probes = [
        (["kscreen-doctor", "-o"],),
        (["wlr-randr"],),
        (["hyprctl", "monitors"],),
        (["xrandr", "--current"],),
    ]
    for (cmd,) in probes:
        if not has_bin(cmd[0]):
            continue
        try:
            out = subprocess.check_output(cmd, stderr=subprocess.DEVNULL, text=True, timeout=2.0)
            for m in re.finditer(r"(\d{3,5})x(\d{3,5})", out):
                w, h = int(m.group(1)), int(m.group(2))
                if w >= 640 and h >= 480:
                    return w, h
        except Exception:
            pass
    return 1920, 1080


class PortalInput:
    """Persistent org.freedesktop.portal.RemoteDesktop + ScreenCast session."""

    def __init__(self):
        self.bus = None
        self.rd = None
        self.sc = None
        self.session = None
        self.stream_id = None
        self.stream_w = 1920
        self.stream_h = 1080
        self.last_error = ""
        self._dbus_mod = None
        self._loop = None

    def _init_dbus(self):
        if self.bus is not None:
            return True
        try:
            import dbus
            import dbus.mainloop.glib
            from gi.repository import GLib
            dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
            self._dbus_mod = dbus
            self._glib = GLib
            self.bus = dbus.SessionBus()
            obj = self.bus.get_object("org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop")
            self.rd = dbus.Interface(obj, "org.freedesktop.portal.RemoteDesktop")
            self.sc = dbus.Interface(obj, "org.freedesktop.portal.ScreenCast")
            return True
        except Exception as e:
            self.last_error = f"D-Bus portal init failed: {e}"
            return False

    def _call_request(self, fn, *args, timeout=25.0):
        dbus = self._dbus_mod
        result = {"done": False, "code": -1, "res": {}, "timed_out": False}
        loop = self._glib.MainLoop()

        # Pre-subscribe BEFORE calling fn(*args) to prevent missing fast portal Response signals
        handle_token = None
        for a in args:
            if isinstance(a, dict) and "handle_token" in a:
                handle_token = str(a["handle_token"])
                break
        sender = self.bus.get_unique_name().lstrip(":").replace(".", "_")
        expected_path = f"/org/freedesktop/portal/desktop/request/{sender}/{handle_token}" if handle_token else None

        def on_response(response_code, results):
            result["done"] = True
            result["code"] = int(response_code)
            result["res"] = dict(results)
            loop.quit()

        sig = None
        if expected_path:
            sig = self.bus.add_signal_receiver(
                on_response,
                signal_name="Response",
                dbus_interface="org.freedesktop.portal.Request",
                bus_name="org.freedesktop.portal.Desktop",
                path=expected_path,
            )

        req_path = fn(*args)
        if sig is None or str(req_path) != expected_path:
            if sig is not None:
                sig.remove()
            sig = self.bus.add_signal_receiver(
                on_response,
                signal_name="Response",
                dbus_interface="org.freedesktop.portal.Request",
                bus_name="org.freedesktop.portal.Desktop",
                path=req_path,
            )

        def on_timeout():
            if not result["done"]:
                result["timed_out"] = True
                loop.quit()
            return False

        tid = self._glib.timeout_add(int(timeout * 1000), on_timeout)
        try:
            if not result["done"]:
                loop.run()
        finally:
            if not result["timed_out"]:
                try:
                    self._glib.source_remove(tid)
                except Exception:
                    pass
            sig.remove()
        if not result["done"]:
            raise RuntimeError("Portal permission dialog timed out")
        if result["code"] != 0:
            raise RuntimeError(f"Portal request declined or failed (code={result['code']})")
        return result["res"]

    def ensure_connected(self) -> bool:
        if self.session is not None:
            return True
        if not self._init_dbus():
            return False
        dbus = self._dbus_mod
        try:
            tok = f"vouy_{int(time.time()*1000)}"
            res = self._call_request(
                self.rd.CreateSession,
                dbus.Dictionary({"handle_token": f"h1_{tok}", "session_handle_token": tok}, signature="sv"),
                timeout=8.0,
            )
            sess = str(res.get("session_handle", ""))
            if not sess:
                raise RuntimeError("Portal returned empty session_handle")

            saved_token = ""
            if os.path.isfile(TOKEN_FILE):
                try:
                    saved_token = open(TOKEN_FILE, "r", encoding="utf-8").read().strip()
                except Exception:
                    saved_token = ""

            sel_opts = {
                "handle_token": f"h2_{tok}",
                "types": dbus.UInt32(3),         # KEYBOARD (1) | POINTER (2)
                "persist_mode": dbus.UInt32(2),  # Persist until explicitly revoked
            }
            if saved_token:
                sel_opts["restore_token"] = dbus.String(saved_token)
            self._call_request(
                self.rd.SelectDevices,
                dbus.ObjectPath(sess),
                dbus.Dictionary(sel_opts, signature="sv"),
                timeout=8.0,
            )

            # Also select monitor source via ScreenCast so NotifyPointerMotionAbsolute has a real stream node id
            try:
                sc_opts = {
                    "handle_token": f"h3_{tok}",
                    "types": dbus.UInt32(1),        # MONITOR
                    "multiple": dbus.Boolean(False),
                    "cursor_mode": dbus.UInt32(2),
                    "persist_mode": dbus.UInt32(2),
                }
                if saved_token:
                    sc_opts["restore_token"] = dbus.String(saved_token)
                self._call_request(
                    self.sc.SelectSources,
                    dbus.ObjectPath(sess),
                    dbus.Dictionary(sc_opts, signature="sv"),
                    timeout=8.0,
                )
            except Exception:
                pass

            start_res = self._call_request(
                self.rd.Start,
                dbus.ObjectPath(sess),
                "",
                dbus.Dictionary({"handle_token": f"h4_{tok}"}, signature="sv"),
                timeout=45.0,
            )
            new_token = str(start_res.get("restore_token", ""))
            if new_token:
                try:
                    with open(TOKEN_FILE, "w", encoding="utf-8") as f:
                        f.write(new_token)
                    os.chmod(TOKEN_FILE, 0o600)
                except Exception:
                    pass

            streams = start_res.get("streams", [])
            if streams:
                node_id, props = streams[0]
                self.stream_id = int(node_id)
                sz = props.get("size")
                if sz and len(sz) == 2:
                    self.stream_w, self.stream_h = int(sz[0]), int(sz[1])
            else:
                self.stream_w, self.stream_h = detect_screen_size()

            self.session = dbus.ObjectPath(sess)
            self.last_error = ""
            return True
        except Exception as e:
            self.last_error = str(e)
            self.session = None
            # Clear stale token if restore failed
            if "declined" in self.last_error.lower() or "failed" in self.last_error.lower():
                try:
                    if os.path.isfile(TOKEN_FILE):
                        os.remove(TOKEN_FILE)
                except Exception:
                    pass
            return False

    def move_abs(self, x_px: float, y_px: float):
        dbus = self._dbus_mod
        empty = dbus.Dictionary({}, signature="sv")
        if self.stream_id is not None:
            self.rd.NotifyPointerMotionAbsolute(
                self.session, empty, dbus.UInt32(self.stream_id), dbus.Double(x_px), dbus.Double(y_px)
            )
        else:
            # Fallback: reset to top-left then relative move
            self.rd.NotifyPointerMotion(self.session, empty, dbus.Double(-10000.0), dbus.Double(-10000.0))
            self.rd.NotifyPointerMotion(self.session, empty, dbus.Double(x_px), dbus.Double(y_px))

    def click_button(self, btn: int, count: int = 1):
        dbus = self._dbus_mod
        empty = dbus.Dictionary({}, signature="sv")
        for _ in range(count):
            self.rd.NotifyPointerButton(self.session, empty, dbus.Int32(btn), dbus.UInt32(1))
            time.sleep(0.025)
            self.rd.NotifyPointerButton(self.session, empty, dbus.Int32(btn), dbus.UInt32(0))
            if count > 1:
                time.sleep(0.06)

    def button_state(self, btn: int, pressed: bool):
        dbus = self._dbus_mod
        empty = dbus.Dictionary({}, signature="sv")
        self.rd.NotifyPointerButton(self.session, empty, dbus.Int32(btn), dbus.UInt32(1 if pressed else 0))

    def scroll(self, dy: int, dx: int = 0):
        dbus = self._dbus_mod
        empty = dbus.Dictionary({}, signature="sv")
        if dy != 0:
            steps = max(1, min(20, abs(dy) // 80 or 1))
            signed = steps if dy < 0 else -steps  # Wayland discrete: positive = down
            self.rd.NotifyPointerAxisDiscrete(self.session, empty, dbus.UInt32(0), dbus.Int32(signed))
        if dx != 0:
            steps = max(1, min(20, abs(dx) // 80 or 1))
            signed = steps if dx > 0 else -steps
            self.rd.NotifyPointerAxisDiscrete(self.session, empty, dbus.UInt32(1), dbus.Int32(signed))

    def _char_to_keysym(self, ch: str) -> int:
        cp = ord(ch)
        if ch == "\n":
            return 0xFF0D
        if ch == "\t":
            return 0xFF09
        if 0x20 <= cp <= 0x7E:
            return cp
        return 0x01000000 | cp

    def key_combo(self, combo: str):
        dbus = self._dbus_mod
        empty = dbus.Dictionary({}, signature="sv")
        # Split on '+' only so keys like '-' (ctrl+-) are preserved cleanly
        parts = [p.strip() for p in combo.split("+") if p.strip()]
        if not parts:
            return
        syms = []
        for p in parts:
            low = p.lower()
            if low in KEYSYMS:
                syms.append(KEYSYMS[low])
            elif len(p) == 1:
                syms.append(self._char_to_keysym(p))
            else:
                syms.append(KEYSYMS.get(low, ord(p[0])))
        for s in syms:
            self.rd.NotifyKeyboardKeysym(self.session, empty, dbus.Int32(s), dbus.UInt32(1))
            time.sleep(0.012)
        for s in reversed(syms):
            self.rd.NotifyKeyboardKeysym(self.session, empty, dbus.Int32(s), dbus.UInt32(0))
            time.sleep(0.012)

    def type_text(self, text: str):
        dbus = self._dbus_mod
        empty = dbus.Dictionary({}, signature="sv")
        # For long or multiline/unicode text, wl-copy + Ctrl+V is instant & lossless
        if (len(text) > 48 or "\n" in text or any(ord(c) > 127 for c in text)) and has_bin("wl-copy"):
            subprocess.run(["wl-copy", "--"], input=text.encode("utf-8"), check=False, timeout=2.0)
            time.sleep(0.03)
            self.key_combo("ctrl+v")
            return
        for ch in text:
            sym = self._char_to_keysym(ch)
            self.rd.NotifyKeyboardKeysym(self.session, empty, dbus.Int32(sym), dbus.UInt32(1))
            self.rd.NotifyKeyboardKeysym(self.session, empty, dbus.Int32(sym), dbus.UInt32(0))
            time.sleep(0.008)


class LinuxComputerUse:
    def __init__(self):
        self.portal = PortalInput()
        self.screen_w, self.screen_h = detect_screen_size()

    def _resolve_xy(self, x, y) -> tuple[float, float]:
        sw, sh = (self.portal.stream_w, self.portal.stream_h) if self.portal.session else (self.screen_w, self.screen_h)
        fx = float(x if x is not None else 0.5)
        fy = float(y if y is not None else 0.5)
        if 0.0 <= fx <= 1.0 and 0.0 <= fy <= 1.0:
            return fx * sw, fy * sh
        return max(0.0, min(sw - 1.0, fx)), max(0.0, min(sh - 1.0, fy))

    # --- Window Management (KWin Plasma 6, Hyprland, Sway, X11 wmctrl) ---
    def _kwin_eval(self, js_body: str, timeout: float = 2.5):
        """Run a tiny KWin Plasma 6 script and collect its JSON result via a one-shot D-Bus callback."""
        if not has_bin("qdbus-qt6") and not has_bin("qdbus"):
            return None
        qdbus = "qdbus-qt6" if has_bin("qdbus-qt6") else "qdbus"
        try:
            import dbus
            import dbus.service
            import dbus.mainloop.glib
            from gi.repository import GLib
            dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
            bus = dbus.SessionBus()
            svc_name = f"uy.vo.VouyKWin{os.getpid()}_{int(time.time()*1000)%100000}"
            bus_name = dbus.service.BusName(svc_name, bus)
            result = {"payload": None}
            loop = GLib.MainLoop()

            class Receiver(dbus.service.Object):
                @dbus.service.method(svc_name, in_signature="s", out_signature="")
                def report(self, data):
                    result["payload"] = str(data)
                    loop.quit()

            recv = Receiver(bus, "/Result")
            script_code = (
                f"var __out = (function(){{ {js_body} }})();\n"
                f"callDBus('{svc_name}', '/Result', '{svc_name}', 'report', JSON.stringify(__out));\n"
            )
            tf = tempfile.NamedTemporaryFile("w", suffix=".js", delete=False, encoding="utf-8")
            tf.write(script_code)
            tf.close()
            plugin_name = f"vouy_cu_{int(time.time()*1000)%1000000}"
            try:
                subprocess.run([qdbus, "org.kde.KWin", "/Scripting", "org.kde.kwin.Scripting.loadScript", tf.name, plugin_name],
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=2.0, check=True)
                subprocess.run([qdbus, "org.kde.KWin", "/Scripting", "org.kde.kwin.Scripting.start"],
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=2.0, check=True)
                tid = GLib.timeout_add(int(timeout * 1000), lambda: (loop.quit(), False)[1])
                try:
                    loop.run()
                finally:
                    GLib.source_remove(tid)
                subprocess.run([qdbus, "org.kde.KWin", "/Scripting", "org.kde.kwin.Scripting.unloadScript", plugin_name],
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=1.5)
            finally:
                recv.remove_from_connection()
                del bus_name
                try:
                    os.unlink(tf.name)
                except Exception:
                    pass
            if result["payload"] is not None:
                return json.loads(result["payload"])
        except Exception:
            return None
        return None

    def list_windows(self) -> list[dict]:
        # 1. KDE Plasma 6 KWin Wayland
        kwin = self._kwin_eval("""
            var list = workspace.windowList ? workspace.windowList() : (workspace.clientList ? workspace.clientList() : []);
            var out = [];
            for (var i = 0; i < list.length; i++) {
                var w = list[i];
                if (!w || w.skipTaskbar || w.specialWindow) continue;
                var g = w.frameGeometry || w.geometry || {x:0,y:0,width:0,height:0};
                out.push({
                    title: String(w.caption || ""),
                    app: String(w.resourceClass || w.resourceName || ""),
                    pid: Number(w.pid || 0),
                    active: Boolean(workspace.activeWindow === w),
                    minimized: Boolean(w.minimized),
                    x: Math.round(g.x), y: Math.round(g.y),
                    width: Math.round(g.width), height: Math.round(g.height)
                });
            }
            return out;
        """)
        if isinstance(kwin, list) and kwin:
            return kwin

        # 2. Hyprland
        if has_bin("hyprctl"):
            try:
                raw = subprocess.check_output(["hyprctl", "clients", "-j"], stderr=subprocess.DEVNULL, text=True, timeout=2.0)
                arr = json.loads(raw)
                return [{
                    "title": w.get("title", ""),
                    "app": w.get("class", ""),
                    "pid": w.get("pid", 0),
                    "active": bool(w.get("focusHistoryID") == 0),
                    "x": (w.get("at") or [0, 0])[0],
                    "y": (w.get("at") or [0, 0])[1],
                    "width": (w.get("size") or [0, 0])[0],
                    "height": (w.get("size") or [0, 0])[1],
                } for w in arr]
            except Exception:
                pass

        # 3. X11 wmctrl
        if has_bin("wmctrl"):
            try:
                raw = subprocess.check_output(["wmctrl", "-lpG"], stderr=subprocess.DEVNULL, text=True, timeout=2.0)
                wins = []
                for line in raw.splitlines():
                    parts = line.split(None, 7)
                    if len(parts) >= 8:
                        wins.append({
                            "id": parts[0],
                            "pid": int(parts[2]) if parts[2].isdigit() else 0,
                            "x": int(parts[3]), "y": int(parts[4]),
                            "width": int(parts[5]), "height": int(parts[6]),
                            "title": parts[7].strip(),
                            "app": "",
                        })
                if wins:
                    return wins
            except Exception:
                pass

        return []

    def window_action(self, target: str, win_op: str = "focus", bounds: dict | None = None) -> dict:
        needle = target.strip().lower()
        if not needle:
            return {"ok": False, "error": "Missing app or window title"}
        esc = json.dumps(needle)
        op_js = json.dumps(win_op.lower())
        b_js = json.dumps(bounds or {})
        res = self._kwin_eval(f"""
            var needle = {esc};
            var op = {op_js};
            var b = {b_js};
            var list = workspace.windowList ? workspace.windowList() : (workspace.clientList ? workspace.clientList() : []);
            var hit = null;
            for (var i = 0; i < list.length; i++) {{
                var w = list[i];
                if (!w || w.specialWindow) continue;
                var cap = String(w.caption || "").toLowerCase();
                var cls = String(w.resourceClass || "").toLowerCase();
                var resn = String(w.resourceName || "").toLowerCase();
                if (cap.indexOf(needle) !== -1 || cls.indexOf(needle) !== -1 || resn.indexOf(needle) !== -1) {{
                    hit = w;
                    break;
                }}
            }}
            if (!hit) return {{ok: false, error: "Window not found: " + needle}};
            if (op === "close") {{
                hit.closeWindow();
            }} else if (op === "minimize") {{
                hit.minimized = true;
            }} else if (op === "maximize") {{
                hit.minimized = false;
                workspace.activeWindow = hit;
                if (hit.setMaximize) hit.setMaximize(true, true);
            }} else if (op === "move_resize" && b.width && b.height) {{
                hit.minimized = false;
                workspace.activeWindow = hit;
                hit.frameGeometry = {{x: Number(b.x||0), y: Number(b.y||0), width: Number(b.width), height: Number(b.height)}};
            }} else {{
                hit.minimized = false;
                workspace.activeWindow = hit;
            }}
            var g = hit.frameGeometry || {{x:0,y:0,width:0,height:0}};
            return {{ok: true, title: String(hit.caption || ""), app: String(hit.resourceClass || ""), x: Math.round(g.x), y: Math.round(g.y), width: Math.round(g.width), height: Math.round(g.height)}};
        """)
        if isinstance(res, dict):
            return res

        if has_bin("hyprctl"):
            subprocess.run(["hyprctl", "dispatch", "focuswindow", f"class:.*{needle}.*"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            return {"ok": True, "focused": target}
        if has_bin("wmctrl"):
            flag = "-c" if win_op == "close" else "-a"
            ok = subprocess.run(["wmctrl", flag, target], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0
            return {"ok": ok, "target": target}
        return {"ok": False, "error": f"Could not {win_op} window '{target}'"}

    # --- Fast AT-SPI2 UI Tree Reader + click_text ---
    def read_ui(self, app_filter: str = "", max_items: int = 80) -> dict:
        elements = []
        active_app = ""
        try:
            import pyatspi
            desktop = pyatspi.Registry.getDesktop(0)
            filt = app_filter.strip().lower()
            sw, sh = self.screen_w, self.screen_h

            def walk(node, depth=0):
                if len(elements) >= max_items or depth > 14 or node is None:
                    return
                try:
                    role = node.getRoleName()
                    name = (node.name or "").strip()
                    text_val = ""
                    try:
                        ti = node.queryText()
                        if ti:
                            text_val = ti.getText(0, min(140, ti.characterCount)).strip()
                    except Exception:
                        pass
                    interesting = role in (
                        "push button", "toggle button", "radio button", "check box",
                        "link", "menu item", "page tab", "entry", "text", "password text",
                        "combo box", "list item", "tree item", "heading", "document web",
                        "label", "table cell", "icon",
                    )
                    if interesting and (name or text_val):
                        try:
                            comp = node.queryComponent()
                            ext = comp.getExtents(pyatspi.DESKTOP_COORDS)
                            if ext.width > 2 and ext.height > 2 and ext.x >= -10 and ext.y >= -10:
                                cx = ext.x + ext.width / 2.0
                                cy = ext.y + ext.height / 2.0
                                item = {
                                    "role": role,
                                    "name": name[:80],
                                    "cx": round(cx),
                                    "cy": round(cy),
                                    "norm_x": round(cx / max(1, sw), 4),
                                    "norm_y": round(cy / max(1, sh), 4),
                                    "w": ext.width,
                                    "h": ext.height,
                                }
                                if text_val and text_val != name:
                                    item["text"] = text_val[:100]
                                elements.append(item)
                        except Exception:
                            pass
                    n = min(node.childCount, 40)
                    for i in range(n):
                        if len(elements) >= max_items:
                            break
                        walk(node.getChildAtIndex(i), depth + 1)
                except Exception:
                    return

            for app in desktop:
                if app is None:
                    continue
                aname = (app.name or "").strip()
                if filt and filt not in aname.lower():
                    continue
                if not active_app:
                    active_app = aname
                walk(app, 0)
                if len(elements) >= max_items:
                    break
        except Exception as e:
            return {"ok": False, "error": f"AT-SPI2 unavailable: {e}", "elements": []}

        return {"ok": True, "app": active_app, "count": len(elements), "elements": elements}

    def _front(self) -> dict:
        """The window to work in: the active one, or the first one that is not Vouy."""
        wins = self.list_windows()
        mine = lambda w: "vouy" in str(w.get("app", "")).lower()
        active = next((w for w in wins if w.get("active")), None)
        if active and not mine(active):
            return active
        return next((w for w in wins if not mine(w)), active or {})

    def _make_ready(self):
        """Keys and clicks must land in that window, not in Vouy."""
        active = next((w for w in self.list_windows() if w.get("active")), None)
        if active and "vouy" in str(active.get("app", "")).lower():
            to = self._front()
            if to and to is not active and (to.get("title") or to.get("app")):
                self.window_action(str(to.get("title") or to.get("app")), "focus")
                time.sleep(0.12)

    def scene(self) -> dict:
        """The window in front with what can be used in it."""
        win = self._front()
        app_name, title = str(win.get("app") or ""), str(win.get("title") or "")
        import pyatspi
        kinds = {
            "push button", "button", "toggle button", "radio button", "check box", "link", "menu item", "page tab",
            "entry", "text", "password text", "combo box", "list item", "tree item", "table cell", "slider", "heading", "label",
        }
        frames = []
        for app in pyatspi.Registry.getDesktop(0):
            if app is None or "vouy" in (app.name or "").lower():
                continue
            for i in range(min(app.childCount, 20)):
                try:
                    frame = app.getChildAtIndex(i)
                    on = frame.getState().contains(pyatspi.STATE_ACTIVE)
                    score = 2 * int(bool(title) and (frame.name or "") == title) + int(on)
                    frames.append((score, len(frames), frame, app.name or ""))
                except Exception:
                    continue
        best = max(frames, key=lambda f: (f[0], -f[1]), default=None)
        out, texts, end = [], 0, time.monotonic() + 0.45
        queue = [best[2]] if best and best[0] > 0 else []
        while queue and len(out) < 200 and time.monotonic() < end:
            node = queue.pop(0)
            try:
                role, state = node.getRoleName(), node.getState()
                if role in kinds and state.contains(pyatspi.STATE_SHOWING):
                    box = node.queryComponent().getExtents(pyatspi.DESKTOP_COORDS)
                    name = (node.name or node.description or "").strip()
                    value = ""
                    field = role in ("entry", "text")
                    if field:
                        try:
                            text = node.queryText()
                            value = text.getText(0, min(90, text.characterCount)).strip()
                        except Exception:
                            pass
                    plain = role in ("heading", "label")
                    texts += plain
                    if box.width > 3 and box.height > 3 and (name or field or role == "password text") and not (plain and texts > 45):
                        out.append({
                            "role": "statictext" if plain else role, "name": name[:90], "value": value,
                            "focused": state.contains(pyatspi.STATE_FOCUSED),
                            "cx": round(box.x + box.width / 2), "cy": round(box.y + box.height / 2),
                        })
                queue.extend(c for c in (node.getChildAtIndex(i) for i in range(min(node.childCount, 80))) if c is not None)
            except Exception:
                continue
        return {"ok": True, "app": app_name or (best[3] if best and best[0] > 0 else ""), "title": title, "elements": out}

    def has_app(self, name: str) -> bool:
        low = name.strip().lower()
        if not low or "/" in low:
            return False
        if has_bin(low):
            return True
        dirs = os.environ.get("XDG_DATA_DIRS", "/usr/local/share:/usr/share").split(":")
        dirs += [os.path.expanduser("~/.local/share"), "/var/lib/flatpak/exports/share"]
        for base in dirs:
            try:
                for entry in os.scandir(os.path.join(base, "applications")):
                    if entry.name.endswith(".desktop"):
                        with open(entry.path, encoding="utf-8", errors="ignore") as f:
                            if any(line.strip().lower() == f"name={low}" for line in f.readlines()[:60]):
                                return True
            except OSError:
                continue
        return False

    # --- Fast Downscaled Screenshot ---
    def screenshot(self, max_width: int = 1280) -> dict:
        ts = int(time.time() * 1000)
        raw_png = os.path.join(CACHE_SCREEN, f"raw-{ts}.png")
        out_jpg = os.path.join(CACHE_SCREEN, f"screen-{ts}.jpg")
        attempts = [
            ["spectacle", "-b", "-n", "-f", "-o", raw_png],
            ["grim", raw_png],
            ["gnome-screenshot", "-f", raw_png],
            ["scrot", raw_png],
            ["import", "-window", "root", raw_png],
        ]
        captured = False
        for cmd in attempts:
            if not has_bin(cmd[0]):
                continue
            try:
                st = subprocess.run(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=5.0)
                if st.returncode == 0 and os.path.isfile(raw_png) and os.path.getsize(raw_png) > 0:
                    captured = True
                    break
            except Exception:
                continue
        if not captured:
            return {"ok": False, "error": "No screenshot tool succeeded (tried spectacle, grim, gnome-screenshot, scrot, import)."}

        sw, sh = self.screen_w, self.screen_h
        final_path = raw_png
        out_w, out_h = sw, sh
        try:
            from PIL import Image
            with Image.open(raw_png) as img:
                sw, sh = img.size
                self.screen_w, self.screen_h = sw, sh
                if max_width > 0 and sw > max_width:
                    scale = max_width / float(sw)
                    img = img.resize((max_width, max(1, int(sh * scale))), Image.Resampling.LANCZOS)
                out_w, out_h = img.size
                img.convert("RGB").save(out_jpg, "JPEG", quality=82, optimize=True)
                final_path = out_jpg
            try:
                os.unlink(raw_png)
            except Exception:
                pass
        except Exception:
            pass

        # Prune old cached screenshots (keep newest 12)
        try:
            files = sorted(
                (os.path.join(CACHE_SCREEN, f) for f in os.listdir(CACHE_SCREEN)),
                key=os.path.getmtime,
                reverse=True,
            )
            for old in files[12:]:
                try:
                    os.unlink(old)
                except Exception:
                    pass
        except Exception:
            pass

        wins = self.list_windows()
        active_win = next((w for w in wins if w.get("active")), None)
        return {
            "ok": True,
            "path": final_path,
            "image_width": out_w,
            "image_height": out_h,
            "screen_width": sw,
            "screen_height": sh,
            "active_window": active_win,
        }

    # --- Input Execution (RemoteDesktop Portal -> ydotool -> wtype/xdotool) ---
    def _input_move(self, x_px: float, y_px: float) -> tuple[bool, str]:
        if self.portal.ensure_connected():
            self.portal.move_abs(x_px, y_px)
            return True, "portal"
        if has_bin("ydotool"):
            r = subprocess.run(["ydotool", "mousemove", "--absolute", "-x", str(int(x_px)), "-y", str(int(y_px))],
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            if r.returncode == 0:
                return True, "ydotool"
        if has_bin("xdotool"):
            r = subprocess.run(["xdotool", "mousemove", str(int(x_px)), str(int(y_px))],
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            if r.returncode == 0:
                return True, "xdotool"
        return False, self.portal.last_error or "RemoteDesktop portal declined and neither ydotool nor xdotool is installed."

    def _input_click(self, x_px: float, y_px: float, kind: str) -> tuple[bool, str]:
        if self.portal.ensure_connected():
            self.portal.move_abs(x_px, y_px)
            time.sleep(0.02)
            if kind == "right_click":
                self.portal.click_button(BTN_RIGHT, 1)
            elif kind == "middle_click":
                self.portal.click_button(BTN_MIDDLE, 1)
            elif kind == "double_click":
                self.portal.click_button(BTN_LEFT, 2)
            else:
                self.portal.click_button(BTN_LEFT, 1)
            return True, "portal"
        if has_bin("ydotool"):
            r1 = subprocess.run(["ydotool", "mousemove", "--absolute", "-x", str(int(x_px)), "-y", str(int(y_px))],
                                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            code = "0xC1" if kind == "right_click" else ("0xC2" if kind == "middle_click" else "0xC0")
            r2 = subprocess.run(["ydotool", "click", code], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            if kind == "double_click":
                subprocess.run(["ydotool", "click", code], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            if r1.returncode == 0 and r2.returncode == 0:
                return True, "ydotool"
        if has_bin("xdotool"):
            r1 = subprocess.run(["xdotool", "mousemove", str(int(x_px)), str(int(y_px))], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            btn = "3" if kind == "right_click" else ("2" if kind == "middle_click" else "1")
            args = ["xdotool", "click"] + (["--repeat", "2", "1"] if kind == "double_click" else [btn])
            r2 = subprocess.run(args, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            if r1.returncode == 0 and r2.returncode == 0:
                return True, "xdotool"
        return False, self.portal.last_error or "Pointer control unavailable (approve KDE Remote Desktop permission or install ydotool/xdotool)."

    def _input_drag(self, x1: float, y1: float, x2: float, y2: float) -> tuple[bool, str]:
        if self.portal.ensure_connected():
            self.portal.move_abs(x1, y1)
            time.sleep(0.03)
            self.portal.button_state(BTN_LEFT, True)
            steps = 12
            for i in range(1, steps + 1):
                k = i / float(steps)
                self.portal.move_abs(x1 + (x2 - x1) * k, y1 + (y2 - y1) * k)
                time.sleep(0.015)
            self.portal.button_state(BTN_LEFT, False)
            return True, "portal"
        if has_bin("xdotool"):
            r = subprocess.run(
                ["xdotool", "mousemove", str(int(x1)), str(int(y1)), "mousedown", "1", "mousemove", str(int(x2)), str(int(y2)), "mouseup", "1"],
                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
            )
            if r.returncode == 0:
                return True, "xdotool"
        return False, self.portal.last_error or "Drag unavailable."

    def _input_type(self, text: str) -> tuple[bool, str]:
        if not text:
            return True, "noop"
        if self.portal.ensure_connected():
            self.portal.type_text(text)
            return True, "portal"
        if has_bin("wtype"):
            if subprocess.run(["wtype", "--", text], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0:
                return True, "wtype"
        if has_bin("ydotool"):
            if subprocess.run(["ydotool", "type", "--", text], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0:
                return True, "ydotool"
        if has_bin("xdotool"):
            if subprocess.run(["xdotool", "type", "--clearmodifiers", "--", text], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0:
                return True, "xdotool"
        return False, self.portal.last_error or "Typing unavailable."

    def _input_key(self, combo: str) -> tuple[bool, str]:
        if not combo:
            return True, "noop"
        if self.portal.ensure_connected():
            self.portal.key_combo(combo)
            return True, "portal"
        if has_bin("wtype"):
            if subprocess.run(["wtype", "-k", combo], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0:
                return True, "wtype"
        if has_bin("xdotool"):
            if subprocess.run(["xdotool", "key", combo], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0:
                return True, "xdotool"
        return False, self.portal.last_error or "Key combo unavailable."

    def _input_scroll(self, dy: int, dx: int = 0) -> tuple[bool, str]:
        if self.portal.ensure_connected():
            self.portal.scroll(dy, dx)
            return True, "portal"
        clicks = max(1, abs(dy) // 100)
        if has_bin("ydotool"):
            ydo_dy = -clicks if dy < 0 else clicks
            if subprocess.run(["ydotool", "mousemove", "-w", "--", "0", str(ydo_dy)], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0:
                return True, "ydotool"
        if has_bin("xdotool"):
            btn = "5" if dy < 0 else "4"
            if subprocess.run(["xdotool", "click", "--repeat", str(clicks), btn], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0:
                return True, "xdotool"
        return False, self.portal.last_error or "Scroll unavailable."

    # --- Open App & Browser Super-Actions ---
    def open_app(self, app_name: str) -> dict:
        clean = app_name.strip()
        if not clean:
            return {"ok": False, "error": "Missing app name"}
        # If already open, focus it right away!
        focused = self.window_action(clean, "focus")
        if focused.get("ok"):
            focused["already_open"] = True
            return focused

        low = clean.lower()
        aliases = {
            "chrome": ["google-chrome", "google-chrome-stable", "chromium", "chromium-browser"],
            "google chrome": ["google-chrome", "google-chrome-stable", "chromium"],
            "firefox": ["firefox", "org.mozilla.firefox"],
            "brave": ["brave-browser", "brave"],
            "terminal": ["konsole", "gnome-terminal", "kitty", "alacritty", "wezterm"],
            "files": ["dolphin", "nautilus", "thunar"],
            "code": ["code", "codium"],
            "vscode": ["code", "codium"],
            "settings": ["systemsettings", "gnome-control-center"],
        }
        candidates = aliases.get(low, [low, clean])
        for cand in candidates:
            if has_bin(cand):
                subprocess.Popen([cand], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
                return {"ok": True, "launched": cand}
            if has_bin("gtk-launch"):
                desk = cand if cand.endswith(".desktop") else f"{cand}.desktop"
                if subprocess.run(["gtk-launch", desk], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0:
                    return {"ok": True, "launched": desk}
        if has_bin("xdg-open"):
            subprocess.Popen(["xdg-open", clean], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
            return {"ok": True, "launched": clean}
        return {"ok": False, "error": f"Could not launch '{clean}'"}

    def browser_action(self, req: dict) -> dict:
        op = str(req.get("browser_action") or req.get("op") or "open_url").lower()
        browser_name = str(req.get("browser") or req.get("app") or "").strip()
        if op == "history":
            if browser_name and browser_name.lower() != "firefox":
                return {"ok": False, "error": "Browser history currently supports Firefox on Linux."}
            browser_name = "firefox"
        url = str(req.get("url") or "").strip()
        text = str(req.get("text") or "").strip()

        # Focus requested or any running browser (Firefox / Chrome / Chromium / Brave / Edge)
        target_browsers = [browser_name] if browser_name else ["firefox", "chrome", "chromium", "brave", "edge"]
        focused = None
        for b in target_browsers:
            if not b:
                continue
            r = self.window_action(b, "focus")
            if r.get("ok"):
                focused = r
                break

        if op == "open_url":
            if not url:
                return {"ok": False, "error": "Missing url"}
            if any(ch.isspace() for ch in url):
                return {"ok": False, "error": "Invalid URL containing whitespace"}
            if not re.match(r"^[a-zA-Z][a-zA-Z0-9+.-]*://", url):
                url = "https://" + url
            if not (url.lower().startswith("http://") or url.lower().startswith("https://")):
                return {"ok": False, "error": "Only http:// and https:// URLs are allowed"}
            allowed_browsers = {
                "firefox", "google-chrome", "google-chrome-stable", "chromium",
                "chromium-browser", "brave", "brave-browser", "microsoft-edge", "vivaldi",
            }
            b_low = browser_name.lower()
            if b_low in allowed_browsers and has_bin(b_low):
                subprocess.Popen([b_low, url], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
                return {"ok": True, "browser": b_low, "url": url}
            subprocess.Popen(["xdg-open", url], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
            return {"ok": True, "url": url}

        if op == "list_tabs":
            # Try Chrome/Chromium CDP on 9222 if running with remote debugging, else AT-SPI2 tab roles
            try:
                with urllib.request.urlopen("http://127.0.0.1:9222/json/list", timeout=0.6) as resp:
                    tabs = json.loads(resp.read().decode("utf-8"))
                    return {"ok": True, "source": "cdp", "tabs": [{"title": t.get("title"), "url": t.get("url"), "id": t.get("id")} for t in tabs if t.get("type") == "page"]}
            except Exception:
                ui = self.read_ui(browser_name or "firefox", max_items=60)
                tabs = [e for e in ui.get("elements", []) if e.get("role") == "page tab"]
                return {"ok": True, "source": "at-spi", "tabs": tabs}

        if not focused:
            launched = self.open_app(browser_name or "firefox")
            if not launched.get("ok"):
                return launched
            time.sleep(0.7)

        if op == "history":
            if not focused:
                focused = self.window_action("firefox", "focus")
                if not focused.get("ok"):
                    return focused
            ok, via = self._input_key("ctrl+h")
            return {"ok": ok, "browser_action": op, "via": via}

        key_map = {
            "new_tab": "ctrl+t",
            "close_tab": "ctrl+w",
            "next_tab": "ctrl+tab",
            "prev_tab": "ctrl+shift+tab",
            "back": "alt+left",
            "forward": "alt+right",
            "refresh": "ctrl+r",
            "reload": "ctrl+r",
            "zoom_in": "ctrl+plus",
            "zoom_out": "ctrl+minus",
            "devtools": "ctrl+shift+i",
        }
        if op in key_map:
            ok, why = self._input_key(key_map[op])
            return {"ok": ok, "browser_action": op, "via": why}
        if op == "address_bar" or op == "navigate":
            ok, why = self._input_key("ctrl+l")
            if not ok:
                return {"ok": False, "error": why}
            if url:
                time.sleep(0.06)
                self._input_type(url)
                time.sleep(0.04)
                self._input_key("return")
            return {"ok": True, "browser_action": op, "url": url}
        if op == "find":
            ok, why = self._input_key("ctrl+f")
            if not ok:
                return {"ok": False, "error": why}
            if text:
                time.sleep(0.06)
                self._input_type(text)
                time.sleep(0.04)
                self._input_key("return")
            return {"ok": True, "browser_action": op, "query": text}
        if op == "scroll_down":
            ok, why = self._input_scroll(-420)
            return {"ok": ok, "via": why}
        if op == "scroll_up":
            ok, why = self._input_scroll(420)
            return {"ok": ok, "via": why}
        return {"ok": False, "error": f"Unknown browser_action: {op}"}

    def inspect_state(self, max_ui: int = 16) -> dict:
        """Ultra-fast low-token desktop snapshot: active window, compact window list, and top clickable UI elements."""
        wins = self.list_windows()
        active = next((w for w in wins if w.get("active")), None)
        compact_wins = [
            {
                "app": w.get("app", ""),
                "title": (w.get("title") or "")[:70],
                "active": bool(w.get("active")),
                "x": w.get("x", 0),
                "y": w.get("y", 0),
                "w": w.get("width", w.get("w", 0)),
                "h": w.get("height", w.get("h", 0)),
            }
            for w in wins[:18]
        ]
        ui_elements = []
        active_app = (active or {}).get("app", "")
        if active_app and max_ui > 0:
            ui = self.read_ui(active_app, max_items=max_ui)
            if ui.get("ok"):
                ui_elements = ui.get("elements", [])[:max_ui]
        return {
            "ok": True,
            "screen_width": self.screen_w,
            "screen_height": self.screen_h,
            "active_window": active,
            "windows": compact_wins,
            "ui_elements": ui_elements,
        }

    def handle(self, req: dict) -> dict:
        action = str(req.get("action") or req.get("op") or "").strip().lower()
        if action in ("inspect_state", "state", "desktop_state"):
            return self.inspect_state(max(0, min(120, int(req.get("max_items", 16)))))

        if action == "scene":
            try:
                return self.scene()
            except ImportError:
                return {"ok": False, "error": "Install python3-pyatspi so Vouy can read the screen."}

        if action == "has_app":
            return {"ok": self.has_app(str(req.get("app") or ""))}

        if action == "mouse":
            if os.environ.get("WAYLAND_DISPLAY") is None and has_bin("xdotool"):
                out = subprocess.run(["xdotool", "getmouselocation", "--shell"], capture_output=True, text=True, timeout=1).stdout
                at = dict(line.split("=", 1) for line in out.splitlines() if "=" in line)
                if "X" in at and "Y" in at:
                    return {"ok": True, "x": int(at["X"]), "y": int(at["Y"])}
            return {"ok": False}

        if action in ("click", "double_click", "right_click", "middle_click", "drag", "type", "key", "scroll"):
            self._make_ready()

        if action in ("pill", "callout", "highlight", "point"):
            return {"ok": True, "shown": action}

        if action in ("list_windows", "list_apps"):
            wins = self.list_windows()
            if action == "list_apps":
                apps = sorted({(f"{w['app']}: {w['title']}" if w.get("app") and w.get("title") else (w.get("title") or w.get("app") or "")) for w in wins if w.get("title") or w.get("app")})
                return {"ok": True, "apps": apps, "windows": wins}
            return {"ok": True, "windows": wins, "screen_width": self.screen_w, "screen_height": self.screen_h}

        if action == "focus_window":
            return self.window_action(str(req.get("app") or req.get("title") or req.get("text") or ""), "focus")

        if action == "window_action":
            return self.window_action(
                str(req.get("app") or req.get("title") or ""),
                str(req.get("window_op") or req.get("op") or "focus"),
                req.get("bounds") if isinstance(req.get("bounds"), dict) else None,
            )

        if action in ("read_ui", "read_screen"):
            return self.read_ui(str(req.get("app") or ""), max(1, min(120, int(req.get("max_items", 40)))))

        if action == "click_text":
            needle = str(req.get("text") or "").strip().lower()
            if not needle:
                return {"ok": False, "error": "Missing text to click"}
            ui = self.read_ui(str(req.get("app") or ""), max_items=120)
            for el in ui.get("elements", []):
                if needle in el.get("name", "").lower() or needle in el.get("text", "").lower():
                    ok, via = self._input_click(el["cx"], el["cy"], "click")
                    return {"ok": ok, "clicked": el, "via": via, "x": el["cx"], "y": el["cy"]}
            return {"ok": False, "error": f"Could not find UI element containing '{needle}'"}

        if action == "screenshot":
            return self.screenshot(int(req.get("max_width") or 1280))

        if action == "open_app":
            return self.open_app(str(req.get("app") or ""))

        if action == "open_url":
            return self.browser_action({"browser_action": "open_url", "url": req.get("url", ""), "browser": req.get("app", "")})

        if action == "browser":
            return self.browser_action(req)

        if action == "move":
            x, y = self._resolve_xy(req.get("x"), req.get("y"))
            ok, via = self._input_move(x, y)
            return {"ok": ok, "x": round(x), "y": round(y), "via": via} if ok else {"ok": False, "error": via}

        if action in ("click", "double_click", "right_click", "middle_click"):
            x, y = self._resolve_xy(req.get("x"), req.get("y"))
            ok, via = self._input_click(x, y, action)
            return {"ok": ok, "x": round(x), "y": round(y), "via": via} if ok else {"ok": False, "error": via}

        if action == "drag":
            x1, y1 = self._resolve_xy(req.get("x"), req.get("y"))
            x2, y2 = self._resolve_xy(req.get("to_x"), req.get("to_y"))
            ok, via = self._input_drag(x1, y1, x2, y2)
            return {"ok": ok, "from": [round(x1), round(y1)], "to": [round(x2), round(y2)], "via": via} if ok else {"ok": False, "error": via}

        if action == "type":
            ok, via = self._input_type(str(req.get("text") or ""))
            return {"ok": ok, "via": via} if ok else {"ok": False, "error": via}

        if action == "key":
            ok, via = self._input_key(str(req.get("combo") or req.get("text") or ""))
            return {"ok": ok, "via": via} if ok else {"ok": False, "error": via}

        if action == "scroll":
            dy = int(req.get("dy") if req.get("dy") is not None else -300)
            dx = int(req.get("dx") or 0)
            if "x" in req and "y" in req:
                x, y = self._resolve_xy(req.get("x"), req.get("y"))
                self._input_move(x, y)
            ok, via = self._input_scroll(dy, dx)
            return {"ok": ok, "via": via} if ok else {"ok": False, "error": via}

        if action == "clipboard_get":
            for cmd in (["wl-paste", "--no-newline"], ["xclip", "-o", "-selection", "clipboard"], ["xsel", "-ob"]):
                if has_bin(cmd[0]):
                    try:
                        out = subprocess.check_output(cmd, stderr=subprocess.DEVNULL, text=True, timeout=1.5)
                        return {"ok": True, "text": out[:8000]}
                    except Exception:
                        pass
            return {"ok": False, "error": "Clipboard read unavailable"}

        if action == "clipboard_set":
            txt = str(req.get("text") or "")
            for cmd in (["wl-copy"], ["xclip", "-i", "-selection", "clipboard"], ["xsel", "-ib"]):
                if has_bin(cmd[0]):
                    try:
                        subprocess.run(cmd, input=txt.encode("utf-8"), check=True, timeout=1.5)
                        return {"ok": True}
                    except Exception:
                        pass
            return {"ok": False, "error": "Clipboard write unavailable"}

        if action == "wait":
            ms = max(10, min(10000, int(req.get("ms") or 300)))
            time.sleep(ms / 1000.0)
            return {"ok": True, "waited_ms": ms}

        return {"ok": False, "error": f"Unknown Linux computer_use action: {action}"}


def main():
    import signal
    try:
        signal.signal(signal.SIGCHLD, signal.SIG_IGN)
    except Exception:
        pass
    cu = LinuxComputerUse()
    for raw in sys.stdin:
        line = raw.strip()
        if not line:
            continue
        try:
            req = json.loads(line)
            res = cu.handle(req)
        except Exception as e:
            # If a Wayland portal session died mid-run, reset so next call reconnects cleanly
            if "DBus" in type(e).__name__ or "org.freedesktop" in str(e):
                cu.portal.session = None
            res = {"ok": False, "error": str(e)}
        sys.stdout.write(json.dumps(res) + "\n")
        sys.stdout.flush()


if __name__ == "__main__":
    main()
