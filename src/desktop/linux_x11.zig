//! X11: windows through the window manager's hints, input through XTest.

const std = @import("std");
const desktop = @import("desktop.zig");
const keys = @import("linux_keys.zig");
const sys = @import("linux_sys.zig");
const win = @import("linux_window.zig");
const Allocator = std.mem.Allocator;
const Window = win.Window;

pub const Display = opaque {};
pub const Event = [24]c_long;
pub const Id = c_ulong;

pub const ErrorEvent = extern struct { type: c_int, display: ?*Display, resource: Id, serial: c_ulong, code: u8, request: u8, minor: u8 };
pub const Handler = *const fn (?*Display, *ErrorEvent) callconv(.c) c_int;
pub const LostHandler = *const fn (?*Display) callconv(.c) c_int;
const KeyboardState = extern struct { group: u8, locked_group: u8, base_group: c_ushort, latched_group: c_ushort, mods: u8, base_mods: u8, latched_mods: u8, locked_mods: u8, compat_state: u8, grab_mods: u8, compat_grab_mods: u8, lookup_mods: u8, compat_lookup_mods: u8, buttons: c_ushort };

pub const Lib = struct {
    XInitThreads: *const fn () callconv(.c) c_int,
    XOpenDisplay: *const fn (?[*:0]const u8) callconv(.c) ?*Display,
    XCloseDisplay: *const fn (*Display) callconv(.c) c_int,
    XDefaultRootWindow: *const fn (*Display) callconv(.c) Id,
    XDefaultScreen: *const fn (*Display) callconv(.c) c_int,
    XDisplayWidth: *const fn (*Display, c_int) callconv(.c) c_int,
    XDisplayHeight: *const fn (*Display, c_int) callconv(.c) c_int,
    XConnectionNumber: *const fn (*Display) callconv(.c) c_int,
    XSetErrorHandler: *const fn (?Handler) callconv(.c) ?Handler,
    XSetIOErrorHandler: *const fn (?LostHandler) callconv(.c) ?LostHandler,
    /// Since 1.7. Before it, a lost connection ends the process.
    XSetIOErrorExitHandler: ?*const fn (*Display, *const fn (*Display, ?*anyopaque) callconv(.c) void, ?*anyopaque) callconv(.c) void,
    XSync: *const fn (*Display, c_int) callconv(.c) c_int,
    XFlush: *const fn (*Display) callconv(.c) c_int,
    XPending: *const fn (*Display) callconv(.c) c_int,
    XNextEvent: *const fn (*Display, *Event) callconv(.c) c_int,
    XRefreshKeyboardMapping: *const fn (*Event) callconv(.c) c_int,
    XFree: *const fn (?*anyopaque) callconv(.c) c_int,
    XInternAtom: *const fn (*Display, [*:0]const u8, c_int) callconv(.c) Id,
    XGetWindowProperty: *const fn (*Display, Id, Id, c_long, c_long, c_int, Id, *Id, *c_int, *c_ulong, *c_ulong, *?[*]u8) callconv(.c) c_int,
    XGetGeometry: *const fn (*Display, Id, *Id, *c_int, *c_int, *c_uint, *c_uint, *c_uint, *c_uint) callconv(.c) c_int,
    XTranslateCoordinates: *const fn (*Display, Id, Id, c_int, c_int, *c_int, *c_int, *Id) callconv(.c) c_int,
    XQueryPointer: *const fn (*Display, Id, *Id, *Id, *c_int, *c_int, *c_int, *c_int, *c_uint) callconv(.c) c_int,
    XQueryTree: *const fn (*Display, Id, *Id, *Id, *?[*]Id, *c_uint) callconv(.c) c_int,
    XGetInputFocus: *const fn (*Display, *Id, *c_int) callconv(.c) c_int,
    XSetInputFocus: *const fn (*Display, Id, c_int, c_ulong) callconv(.c) c_int,
    XSendEvent: *const fn (*Display, Id, c_int, c_long, *Event) callconv(.c) c_int,
    XIconifyWindow: *const fn (*Display, Id, c_int) callconv(.c) c_int,
    XDisplayKeycodes: *const fn (*Display, *c_int, *c_int) callconv(.c) c_int,
    XGetKeyboardMapping: *const fn (*Display, u8, c_int, *c_int) callconv(.c) ?[*]c_ulong,
    XChangeKeyboardMapping: *const fn (*Display, c_int, c_int, [*]const c_ulong, c_int) callconv(.c) c_int,
    XkbGetState: *const fn (*Display, c_uint, *KeyboardState) callconv(.c) c_int,
    XkbKeycodeToKeysym: *const fn (*Display, c_uint, c_int, c_int) callconv(.c) c_ulong,
    XkbLockGroup: *const fn (*Display, c_uint, c_uint) callconv(.c) c_int,
    XGetDefault: *const fn (*Display, [*:0]const u8, [*:0]const u8) callconv(.c) ?[*:0]const u8,
    // For the pointer's window.
    XMatchVisualInfo: *const fn (*Display, c_int, c_int, c_int, *anyopaque) callconv(.c) c_int,
    XCreateColormap: *const fn (*Display, Id, ?*anyopaque, c_int) callconv(.c) Id,
    XCreateWindow: *const fn (*Display, Id, c_int, c_int, c_uint, c_uint, c_uint, c_int, c_uint, ?*anyopaque, c_ulong, *anyopaque) callconv(.c) Id,
    XChangeProperty: *const fn (*Display, Id, Id, Id, c_int, c_int, [*]const u8, c_int) callconv(.c) c_int,
    XCreateGC: *const fn (*Display, Id, c_ulong, ?*anyopaque) callconv(.c) ?*anyopaque,
    XCreateImage: *const fn (*Display, ?*anyopaque, c_uint, c_int, c_int, [*]u8, c_uint, c_uint, c_int, c_int) callconv(.c) ?*Image,
    XPutImage: *const fn (*Display, Id, ?*anyopaque, *Image, c_int, c_int, c_int, c_int, c_uint, c_uint) callconv(.c) c_int,
    XMoveResizeWindow: *const fn (*Display, Id, c_int, c_int, c_uint, c_uint) callconv(.c) c_int,
    XMapRaised: *const fn (*Display, Id) callconv(.c) c_int,
    XUnmapWindow: *const fn (*Display, Id) callconv(.c) c_int,
    XGetSelectionOwner: *const fn (*Display, Id) callconv(.c) Id,
};

/// Only the start of it. Xlib makes it, `data` is ours.
pub const Image = extern struct { width: c_int, height: c_int, offset: c_int, format: c_int, data: ?[*]u8, byte_order: c_int };

const Test = struct {
    XTestQueryExtension: *const fn (*Display, *c_int, *c_int, *c_int, *c_int) callconv(.c) c_int,
    XTestFakeKeyEvent: *const fn (*Display, c_uint, c_int, c_ulong) callconv(.c) c_int,
    XTestFakeButtonEvent: *const fn (*Display, c_uint, c_int, c_ulong) callconv(.c) c_int,
    XTestFakeMotionEvent: *const fn (*Display, c_int, c_int, c_int, c_ulong) callconv(.c) c_int,
};

const Monitor = extern struct { name: Id, primary: c_int, automatic: c_int, outputs: c_int, x: c_int, y: c_int, width: c_int, height: c_int, mm_width: c_int, mm_height: c_int, list: ?*anyopaque };
const Randr = struct {
    XRRQueryExtension: *const fn (*Display, *c_int, *c_int) callconv(.c) c_int,
    XRRGetMonitors: *const fn (*Display, Id, c_int, *c_int) callconv(.c) ?[*]Monitor,
    XRRFreeMonitors: *const fn ([*]Monitor) callconv(.c) void,
};

pub var x: Lib = undefined;
var loaded: enum { no, yes, missing } = .no;
var xtest: ?Test = null;
var randr: ?Randr = null;

var display: ?*Display = null;
var root: Id = 0;
var lost = false;

/// The displays that are ours. Errors on others go to who had them before.
var ours: [2]std.atomic.Value(?*Display) = @splat(.init(null));
var before: ?Handler = null;
var before_lost: ?LostHandler = null;
/// An error came since this was last cleared, on the driver's own display.
var failed: std.atomic.Value(bool) = .init(false);

fn isOurs(d: ?*Display) bool {
    for (&ours) |*o| if (d != null and o.load(.acquire) == d) return true;
    return false;
}

fn onError(d: ?*Display, e: *ErrorEvent) callconv(.c) c_int {
    // Windows close while they are read. That is no reason to end the app.
    if (isOurs(d)) {
        if (d == ours[0].load(.acquire)) failed.store(true, .release);
        return 0;
    }
    return if (before) |b| b(d, e) else 0;
}

fn onLost(d: ?*Display) callconv(.c) c_int {
    if (isOurs(d)) return 0;
    return if (before_lost) |b| b(d) else 0;
}

fn onExit(d: *Display, _: ?*anyopaque) callconv(.c) void {
    if (d == ours[0].load(.acquire)) lost = true else gone.store(true, .release);
}

/// The pointer's connection is gone.
pub var gone: std.atomic.Value(bool) = .init(false);

/// Opens the libraries. Safe to ask again.
pub fn load() bool {
    if (loaded == .no) {
        loaded = .missing;
        if (sys.load(Lib, &.{ "libX11.so.6", "libX11.so" })) |l| {
            x = l;
            _ = x.XInitThreads();
            loaded = .yes;
        }
        xtest = sys.load(Test, &.{ "libXtst.so.6", "libXtst.so" });
        randr = sys.load(Randr, &.{ "libXrandr.so.2", "libXrandr.so" });
    }
    return loaded == .yes;
}

/// Puts our handler in front. Another library may have set its own since.
fn guard() void {
    const old = x.XSetErrorHandler(onError);
    if (old != @as(?Handler, onError)) before = old;
    const old_lost = x.XSetIOErrorHandler(onLost);
    if (old_lost != @as(?LostHandler, onLost)) before_lost = old_lost;
}

/// Opens a connection of its own. `slot` 0 is the driver, 1 the pointer.
pub fn connect(slot: u1) ?*Display {
    if (!load()) return null;
    guard();
    const d = x.XOpenDisplay(null) orelse return null;
    ours[slot].store(d, .release);
    if (x.XSetIOErrorExitHandler) |set| set(d, onExit, null);
    return d;
}

fn open() desktop.Failure!*Display {
    if (lost) {
        // What is left of a lost connection cannot be closed safely.
        display = null;
        lost = false;
    }
    const d = display orelse d: {
        const d = connect(0) orelse return error.Unsupported;
        root = x.XDefaultRootWindow(d);
        display = d;
        break :d d;
    };
    guard();
    // Learns about a changed layout.
    _ = x.XSync(d, 0);
    drain(d);
    return d;
}

fn drain(d: *Display) void {
    while (x.XPending(d) > 0) {
        var e: Event = undefined;
        _ = x.XNextEvent(d, &e);
        if (@as(*c_int, @ptrCast(&e)).* == 34) _ = x.XRefreshKeyboardMapping(&e); // MappingNotify
    }
}

fn atom(d: *Display, comptime name: [:0]const u8) Id {
    const kept = struct {
        // Keeps one for each name.
        const of = name;
        var id: Id = 0;
        var from: ?*Display = null;
    };
    if (kept.id == 0 or kept.from != d) {
        kept.id = x.XInternAtom(d, kept.of, 0);
        kept.from = d;
    }
    return kept.id;
}

/// A property's bytes. Those of 32 bits come as longs.
fn property(arena: Allocator, d: *Display, w: Id, name: Id) ?[]align(8) const u8 {
    var kind: Id = 0;
    var format: c_int = 0;
    var n: c_ulong = 0;
    var rest: c_ulong = 0;
    var data: ?[*]u8 = null;
    if (x.XGetWindowProperty(d, w, name, 0, 64 * 1024, 0, 0, &kind, &format, &n, &rest, &data) != 0) return null;
    const from = data orelse return null;
    defer _ = x.XFree(from);
    const size: usize = switch (format) {
        8 => 1,
        16 => 2,
        32 => @sizeOf(c_long),
        else => return null,
    };
    const out = arena.alignedAlloc(u8, .@"8", n * size) catch return null;
    @memcpy(out, from[0..out.len]);
    return out;
}

fn longs(arena: Allocator, d: *Display, w: Id, name: Id) []const c_ulong {
    const bytes = property(arena, d, w, name) orelse return &.{};
    return std.mem.bytesAsSlice(c_ulong, bytes[0 .. bytes.len / @sizeOf(c_ulong) * @sizeOf(c_ulong)]);
}

fn has(list: []const c_ulong, one: Id) bool {
    return std.mem.findScalar(c_ulong, list, one) != null;
}

/// Text in UTF-8. Old programs write Latin-1.
fn words(arena: Allocator, bytes: []const u8) []const u8 {
    if (std.unicode.utf8ValidateSlice(bytes)) return bytes;
    var out: std.ArrayList(u8) = .empty;
    for (bytes) |b| {
        var buf: [4]u8 = undefined;
        const n = std.unicode.utf8Encode(b, &buf) catch continue;
        out.appendSlice(arena, buf[0..n]) catch break;
    }
    return out.items;
}

fn titleOf(arena: Allocator, d: *Display, w: Id) []const u8 {
    const own = property(arena, d, w, atom(d, "_NET_WM_NAME")) orelse "";
    if (own.len > 0) return words(arena, own);
    return words(arena, property(arena, d, w, atom(d, "WM_NAME")) orelse "");
}

fn pidOf(arena: Allocator, d: *Display, w: Id) i32 {
    const pid = longs(arena, d, w, atom(d, "_NET_WM_PID"));
    return if (pid.len > 0) std.math.cast(i32, pid[0]) orelse 0 else 0;
}

/// The windows, the one on top first.
pub fn windows(arena: Allocator) desktop.Failure![]Window {
    const d = try open();
    var ids = longs(arena, d, root, atom(d, "_NET_CLIENT_LIST_STACKING"));
    if (ids.len == 0) ids = longs(arena, d, root, atom(d, "_NET_CLIENT_LIST"));
    const now = activeId(arena, d);
    const here = longs(arena, d, root, atom(d, "_NET_CURRENT_DESKTOP"));
    var out: std.ArrayList(Window) = .empty;
    var i = ids.len;
    while (i > 0) {
        i -= 1;
        const id = ids[i];
        const kinds = longs(arena, d, id, atom(d, "_NET_WM_WINDOW_TYPE"));
        if (has(kinds, atom(d, "_NET_WM_WINDOW_TYPE_DESKTOP")) or has(kinds, atom(d, "_NET_WM_WINDOW_TYPE_DOCK"))) continue;
        const state = longs(arena, d, id, atom(d, "_NET_WM_STATE"));
        const place = longs(arena, d, id, atom(d, "_NET_WM_DESKTOP"));
        const everywhere = place.len == 0 or place[0] & 0xffff_ffff == 0xffff_ffff;
        const away = has(state, atom(d, "_NET_WM_STATE_HIDDEN")) or (!everywhere and here.len > 0 and here[0] != place[0]);
        // Two names, each ending in a zero. The second is the app's.
        const class = std.mem.trimEnd(u8, property(arena, d, id, atom(d, "WM_CLASS")) orelse "", "\x00");
        const app = if (std.mem.findScalar(u8, class, 0)) |at| class[at + 1 ..] else class;
        const box = boxOf(d, id) orelse continue;
        const frame = longs(arena, d, id, atom(d, "_NET_FRAME_EXTENTS"));
        var outer = box;
        if (frame.len == 4) {
            const f: [4]i32 = .{ small(frame[0]), small(frame[1]), small(frame[2]), small(frame[3]) };
            outer = .{ .x = box.x - f[0], .y = box.y - f[2], .w = box.w + f[0] + f[1], .h = box.h + f[2] + f[3] };
        }
        try out.append(arena, .{
            .id = id,
            .app = words(arena, app),
            .title = titleOf(arena, d, id),
            .pid = pidOf(arena, d, id),
            .active = id == now,
            .away = away,
            .maximized = has(state, atom(d, "_NET_WM_STATE_MAXIMIZED_VERT")) and has(state, atom(d, "_NET_WM_STATE_MAXIMIZED_HORZ")),
            .box = outer,
            .left = box.x,
            .top = box.y,
        });
    }
    return out.items;
}

fn small(v: c_ulong) i32 {
    return @intCast(@min(v & 0xffff_ffff, 10_000));
}

fn boxOf(d: *Display, w: Id) ?win.Rect {
    var r: Id = 0;
    var at: [2]c_int = .{ 0, 0 };
    var size: [2]c_uint = .{ 0, 0 };
    var other: [2]c_uint = .{ 0, 0 };
    if (x.XGetGeometry(d, w, &r, &at[0], &at[1], &size[0], &size[1], &other[0], &other[1]) == 0) return null;
    var child: Id = 0;
    _ = x.XTranslateCoordinates(d, w, root, 0, 0, &at[0], &at[1], &child);
    return .{ .x = at[0], .y = at[1], .w = @intCast(size[0]), .h = @intCast(size[1]) };
}

fn activeId(arena: Allocator, d: *Display) Id {
    const now = longs(arena, d, root, atom(d, "_NET_ACTIVE_WINDOW"));
    return if (now.len > 0) now[0] else 0;
}

/// Whether the keyboard writes into a window of this process.
pub fn typingIntoOwn(arena: Allocator) desktop.Failure!bool {
    const d = try open();
    var w: Id = 0;
    var revert: c_int = 0;
    _ = x.XGetInputFocus(d, &w, &revert);
    // 0 is none, 1 is the window under the mouse.
    if (w <= 1) w = activeId(arena, d);
    // The focus may be on a part of the window.
    for (0..8) |_| {
        if (w <= 1 or w == root) return false;
        const pid = pidOf(arena, d, w);
        if (pid != 0) return pid == std.c.getpid();
        var r: Id = 0;
        var parent: Id = 0;
        var kids: ?[*]Id = null;
        var n: c_uint = 0;
        if (x.XQueryTree(d, w, &r, &parent, &kids, &n) == 0) return false;
        if (kids) |k| _ = x.XFree(k);
        w = parent;
    }
    return false;
}

fn message(d: *Display, w: Id, kind: Id, data: [5]c_long) void {
    var e: Event = @splat(0);
    const m: *extern struct { type: c_int, serial: c_ulong, sent: c_int, display: ?*Display, window: Id, kind: Id, format: c_int, data: [5]c_long } = @ptrCast(&e);
    m.type = 33; // ClientMessage
    m.window = w;
    m.kind = kind;
    m.format = 32;
    m.data = data;
    _ = x.XSendEvent(d, root, 0, (1 << 19) | (1 << 20), &e); // To the window manager.
}

pub fn act(arena: Allocator, w: Window, op: win.Op) desktop.Failure!void {
    const d = try open();
    const id: Id = @intCast(w.id);
    switch (op) {
        .focus => {},
        .minimize => {
            _ = x.XIconifyWindow(d, id, x.XDefaultScreen(d));
            _ = x.XSync(d, 0);
            return;
        },
        .close => {
            message(d, id, atom(d, "_NET_CLOSE_WINDOW"), .{ 0, 2, 0, 0, 0 });
            _ = x.XSync(d, 0);
            return;
        },
        .maximize => message(d, id, atom(d, "_NET_WM_STATE"), .{ 1, @intCast(atom(d, "_NET_WM_STATE_MAXIMIZED_VERT")), @intCast(atom(d, "_NET_WM_STATE_MAXIMIZED_HORZ")), 2, 0 }),
    }
    message(d, id, atom(d, "_NET_ACTIVE_WINDOW"), .{ 2, 0, 0, 0, 0 });
    _ = x.XSync(d, 0);
    const end = sys.now() + 500;
    while (activeId(arena, d) != id) {
        if (sys.now() > end) return error.Refused;
        sys.sleep(10);
    }
    // The manager thinks this window still had the keyboard when our panel,
    // which it does not know, took it.
    if (try typingIntoOwn(arena)) {
        _ = x.XSetInputFocus(d, id, 2, 0);
        _ = x.XSync(d, 0);
        if (try typingIntoOwn(arena)) return error.Refused;
    }
}

/// Gives the keyboard to a window of ours that no window manager knows.
pub fn focusOwn(arena: Allocator, title: []const u8) desktop.Failure!void {
    const d = try open();
    if (title.len == 0) return error.BadRequest;
    const end = sys.now() + 300;
    while (true) {
        if (ownWindow(arena, d, title)) |w| {
            failed.store(false, .release);
            _ = x.XSetInputFocus(d, w, 2, 0); // RevertToParent, CurrentTime
            _ = x.XSync(d, 0);
            // It fails while the window is not on the screen yet.
            if (!failed.load(.acquire)) return;
        }
        if (sys.now() > end) return error.NotFound;
        sys.sleep(15);
    }
}

fn ownWindow(arena: Allocator, d: *Display, title: []const u8) ?Id {
    var r: Id = 0;
    var parent: Id = 0;
    var kids: ?[*]Id = null;
    var n: c_uint = 0;
    if (x.XQueryTree(d, root, &r, &parent, &kids, &n) == 0) return null;
    const list = kids orelse return null;
    defer _ = x.XFree(list);
    var i: usize = n;
    while (i > 0) {
        i -= 1;
        if (!std.mem.eql(u8, titleOf(arena, d, list[i]), title)) continue;
        const pid = pidOf(arena, d, list[i]);
        if (pid == 0 or pid == std.c.getpid()) return list[i];
    }
    return null;
}

pub fn screen() desktop.Failure!win.Rect {
    const d = try open();
    if (randr) |r| {
        var a: c_int = 0;
        var b: c_int = 0;
        if (r.XRRQueryExtension(d, &a, &b) != 0) {
            var n: c_int = 0;
            if (r.XRRGetMonitors(d, root, 1, &n)) |list| {
                defer r.XRRFreeMonitors(list);
                var chosen: ?Monitor = null;
                for (list[0..@intCast(@max(0, n))]) |m| if (chosen == null or m.primary != 0) {
                    chosen = m;
                };
                if (chosen) |m| if (m.width > 0) return .{ .x = m.x, .y = m.y, .w = m.width, .h = m.height };
            }
        }
    }
    const s = x.XDefaultScreen(d);
    return .{ .w = x.XDisplayWidth(d, s), .h = x.XDisplayHeight(d, s) };
}

pub fn mouse() desktop.Failure![2]i32 {
    const d = try open();
    return mouseOn(d, root) orelse error.NotFound;
}

pub fn mouseOn(d: *Display, top: Id) ?[2]i32 {
    var r: Id = 0;
    var child: Id = 0;
    var at: [4]c_int = @splat(0);
    var mask: c_uint = 0;
    if (x.XQueryPointer(d, top, &r, &child, &at[0], &at[1], &at[2], &at[3], &mask) == 0) return null;
    return .{ at[0], at[1] };
}

// Input

const Input = struct { d: *Display, t: Test };

/// What is down now, so nothing stays down whatever happens.
var down: [8]u8 = undefined;
var down_count: usize = 0;
var down_button: c_uint = 0;

fn input() desktop.Failure!Input {
    const d = try open();
    const t = xtest orelse return error.Unsupported;
    var v: [4]c_int = undefined;
    if (t.XTestQueryExtension(d, &v[0], &v[1], &v[2], &v[3]) == 0) return error.Unsupported;
    return .{ .d = d, .t = t };
}

pub fn ready() desktop.Failure!void {
    _ = try input();
}

fn coordinate(v: f64) c_int {
    return @intFromFloat(@round(std.math.clamp(v, -32000, 32000)));
}

pub fn move(px: f64, py: f64) desktop.Failure!void {
    const in = try input();
    _ = in.t.XTestFakeMotionEvent(in.d, -1, coordinate(px), coordinate(py), 0);
    _ = x.XSync(in.d, 0);
}

/// 1 left, 2 middle, 3 right, 4 to 7 the wheel.
pub fn button(which: c_uint, press: bool) desktop.Failure!void {
    const in = try input();
    if (press) down_button = which;
    _ = in.t.XTestFakeButtonEvent(in.d, which, @intFromBool(press), 0);
    _ = x.XSync(in.d, 0);
    if (!press) down_button = 0;
}

fn key(in: Input, code: u8, press: bool) void {
    if (press) {
        if (down_count == down.len) return;
        down[down_count] = code;
        down_count += 1;
    } else for (down[0..down_count], 0..) |k, i| if (k == code) {
        std.mem.copyForwards(u8, down[i .. down_count - 1], down[i + 1 .. down_count]);
        down_count -= 1;
        break;
    };
    _ = in.t.XTestFakeKeyEvent(in.d, code, @intFromBool(press), 0);
}

pub fn release() void {
    const d = display orelse return;
    const t = xtest orelse return;
    if (lost) {
        down_count = 0;
        down_button = 0;
        return;
    }
    while (down_count > 0) key(.{ .d = d, .t = t }, down[down_count - 1], false);
    if (down_button != 0) _ = t.XTestFakeButtonEvent(d, down_button, 0, 0);
    down_button = 0;
    _ = x.XSync(d, 0);
}

const core = 0x100; // XkbUseCoreKbd

/// The keyboard as it is now.
fn layout(arena: Allocator, d: *Display) desktop.Failure!keys.Layout {
    var low: c_int = 8;
    var high: c_int = 255;
    _ = x.XDisplayKeycodes(d, &low, &high);
    low = std.math.clamp(low, 8, 255);
    high = std.math.clamp(high, low, 255);
    const n: usize = @intCast(high - low + 1);
    const syms = try arena.alloc(u32, n * keys.groups * keys.levels);
    for (0..n) |i| for (0..keys.groups) |g| for (0..keys.levels) |l| {
        const code: c_uint = @intCast(@as(usize, @intCast(low)) + i);
        syms[(i * keys.groups + g) * keys.levels + l] = @truncate(x.XkbKeycodeToKeysym(d, code, @intCast(g), @intCast(l)));
    };
    var s: KeyboardState = std.mem.zeroes(KeyboardState);
    _ = x.XkbGetState(d, core, &s);
    return .{ .first = @intCast(low), .syms = syms, .group = s.group % keys.groups, .caps = s.locked_mods & 2 != 0 };
}

/// Keys the person still holds, such as the shortcut that started this, would
/// turn letters into commands. Waits a moment for them.
fn waitForHands(d: *Display) void {
    const end = sys.now() + 500;
    while (sys.now() < end) : (sys.sleep(15)) {
        var s: KeyboardState = std.mem.zeroes(KeyboardState);
        if (x.XkbGetState(d, core, &s) != 0) return;
        if (s.base_mods & 0b1110_1101 == 0) return; // Not Caps Lock or Num Lock.
    }
}

pub fn combo(arena: Allocator, c: desktop.Combo) desktop.Failure!void {
    const in = try input();
    waitForHands(in.d);
    const l = try layout(arena, in.d);
    var need: struct { shift: bool, level3: bool, code: u8 } = .{ .shift = c.mods.shift, .level3 = false, .code = 0 };
    if (l.find(keys.of(c.key))) |p| {
        need = .{ .shift = c.mods.shift or p.shift, .level3 = p.level3, .code = p.code };
        // Caps Lock changes a letter, never a shortcut.
        if (l.caps and c.key == .char and std.ascii.isAlphabetic(@truncate(c.key.char)) and c.key.char < 0x80) need.shift = c.mods.shift;
    } else switch (c.key) {
        .char => |ch| need.code = keys.latinKey(ch) orelse return error.NotFound,
        .named => return error.NotFound,
    }
    defer release();
    for ([_]struct { bool, u32 }{ .{ c.mods.ctrl, keys.ctrl }, .{ c.mods.alt, keys.alt }, .{ c.mods.super, keys.super }, .{ need.shift, keys.shift }, .{ need.level3, keys.level3 } }) |m| if (m[0]) {
        key(in, (l.find(m[1]) orelse return error.Refused).code, true);
    };
    _ = x.XSync(in.d, 0);
    sys.sleep(8);
    key(in, need.code, true);
    _ = x.XSync(in.d, 0);
    sys.sleep(12);
    key(in, need.code, false);
    release();
}

pub fn text(arena: Allocator, what: []const u8) desktop.Failure!void {
    const in = try input();
    const view = std.unicode.Utf8View.init(what) catch return error.BadRequest;
    waitForHands(in.d);
    const l = try layout(arena, in.d);

    var all: std.ArrayList(u32) = .empty;
    var it = view.iterator();
    while (it.nextCodepoint()) |c| if (c != '\r') try all.append(arena, keys.fromChar(c));

    var buf: [32]u8 = undefined;
    const spare = l.spare(&buf);
    var writer: Writer = .{ .in = in, .layout = l, .group = l.group, .shift = l.find(keys.shift), .level3 = l.find(keys.level3) };
    defer writer.end();

    var at: usize = 0;
    while (at < all.items.len) {
        // As much as the spare keys can hold at once.
        var lent: std.ArrayList(u32) = .empty;
        var to = at;
        while (to < all.items.len) : (to += 1) {
            const sym = all.items[to];
            if (writer.place(sym) != null or std.mem.findScalar(u32, lent.items, sym) != null) continue;
            if (spare.len == 0) return error.Refused;
            if (lent.items.len == spare.len) break;
            try lent.append(arena, sym);
        }
        for (lent.items, spare[0..lent.items.len]) |sym, code| lend(in.d, code, sym);
        defer if (lent.items.len > 0) {
            // Apps look a key up when they get to it, so it has to stay a bit.
            _ = x.XSync(in.d, 0);
            sys.sleep(150);
            for (spare[0..lent.items.len]) |code| lend(in.d, code, 0);
            _ = x.XSync(in.d, 0);
        };
        if (lent.items.len > 0) {
            _ = x.XSync(in.d, 0);
            sys.sleep(20);
        }
        for (all.items[at..to]) |sym| {
            if (std.mem.findScalar(u32, lent.items, sym)) |i| {
                writer.tap(.{ .code = spare[i], .group = writer.group, .shift = false, .level3 = false });
            } else writer.tap(writer.place(sym).?);
        }
        writer.lift();
        at = to;
    }
}

fn lend(d: *Display, code: u8, sym: u32) void {
    const two = [2]c_ulong{ sym, sym };
    _ = x.XChangeKeyboardMapping(d, code, 2, &two, 1);
}

/// Types keys, changing modifiers and the layout only when needed.
const Writer = struct {
    in: Input,
    layout: keys.Layout,
    /// The layout locked now.
    group: u8,
    shift: ?keys.Place,
    level3: ?keys.Place,
    shift_on: bool = false,
    level3_on: bool = false,

    /// Null when the keyboard has no key, or not the modifier it needs.
    fn place(w: *Writer, sym: u32) ?keys.Place {
        const p = w.layout.find(sym) orelse return null;
        if ((p.shift and w.shift == null) or (p.level3 and w.level3 == null)) return null;
        return p;
    }

    fn tap(w: *Writer, p: keys.Place) void {
        if (p.group != w.group) {
            w.lift();
            _ = x.XkbLockGroup(w.in.d, core, p.group);
            w.group = p.group;
        }
        if (p.shift != w.shift_on) if (w.shift) |s| {
            key(w.in, s.code, p.shift);
            w.shift_on = p.shift;
        };
        if (p.level3 != w.level3_on) if (w.level3) |s| {
            key(w.in, s.code, p.level3);
            w.level3_on = p.level3;
        };
        key(w.in, p.code, true);
        key(w.in, p.code, false);
        _ = x.XSync(w.in.d, 0);
        sys.sleep(1);
    }

    fn lift(w: *Writer) void {
        release();
        w.shift_on = false;
        w.level3_on = false;
    }

    fn end(w: *Writer) void {
        w.lift();
        if (w.group != w.layout.group) {
            _ = x.XkbLockGroup(w.in.d, core, w.layout.group);
            _ = x.XSync(w.in.d, 0);
        }
    }
};

test "old titles become UTF-8" {
    var a = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer a.deinit();
    try std.testing.expectEqualStrings("Café", words(a.allocator(), "Caf\xe9"));
    try std.testing.expectEqualStrings("Café", words(a.allocator(), "Café"));
}

test "structures have the sizes of Xlib" {
    if (@sizeOf(c_long) != 8) return;
    try std.testing.expectEqual(40, @sizeOf(ErrorEvent));
    try std.testing.expectEqual(18, @sizeOf(KeyboardState));
    try std.testing.expectEqual(56, @sizeOf(Monitor));
    try std.testing.expectEqual(24, @offsetOf(Image, "data") + 8);
}
