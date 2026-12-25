//! Computer control on Linux. X11 goes through XTest and the window manager.
//! Wayland goes through the RemoteDesktop portal and what the compositor
//! tells. Controls come from AT-SPI on both. Every library is opened at run
//! time, so the app starts without them.

const std = @import("std");
const desktop = @import("desktop.zig");
const apps = @import("linux_apps.zig");
const atspi = @import("linux_atspi.zig");
const compositor = @import("linux_compositor.zig");
const keys = @import("linux_keys.zig");
const pointer = @import("linux_pointer.zig");
const portal = @import("linux_portal.zig");
const sys = @import("linux_sys.zig");
const win = @import("linux_window.zig");
const x11 = @import("linux_x11.zig");
const Allocator = std.mem.Allocator;
const Failure = desktop.Failure;
const Request = desktop.Request;
const Window = win.Window;

const Action = enum {
    scene,
    screen,
    mouse,
    has_app,
    open_app,
    open_url,
    click,
    double_click,
    right_click,
    middle_click,
    move,
    drag,
    scroll,
    type,
    key,
    list_windows,
    focus_window,
    focus_own,
    pointer,
    hide_overlay,
    capturing,
};

pub fn call(arena: Allocator, req: Request, json: *desktop.Answer) Failure!void {
    const action = std.meta.stringToEnum(Action, req.action) orelse return error.Unsupported;
    defer letGo(arena);
    switch (action) {
        .scene => try scene(arena, req, json),
        .screen => {
            const r = try screen(arena);
            try numbers(json, .{ .x = r.x, .y = r.y, .w = r.w, .h = r.h });
        },
        .mouse => {
            // Wayland keeps that to itself.
            if (wayland()) return error.NotFound;
            const at = try x11.mouse();
            try numbers(json, .{ .x = at[0], .y = at[1] });
        },
        .has_app => if (!apps.has(arena, req.app)) return error.NotFound,
        .open_app => try openApp(arena, if (req.app.len > 0) req.app else req.text),
        .open_url => try openUrl(arena, req.url),
        .click => {
            if (req.handle) |h| {
                // Needs no portal, so it asks for nothing.
                try bringFront(arena, false);
                if (atspi.press(h)) return;
            }
            try makeReady(arena, false);
            try click(arena, try target(req), .left, 1);
        },
        .double_click, .right_click, .middle_click => {
            try makeReady(arena, false);
            const which: Button = if (action == .right_click) .right else if (action == .middle_click) .middle else .left;
            try click(arena, try target(req), which, if (action == .double_click) 2 else 1);
        },
        .move => try move(arena, try target(req)),
        .drag => {
            const to: [2]f64 = .{ req.to_x orelse return error.BadRequest, req.to_y orelse return error.BadRequest };
            try makeReady(arena, false);
            try drag(arena, try target(req), to);
        },
        .scroll => {
            try makeReady(arena, false);
            if (req.x != null and req.y != null) try move(arena, .{ req.x.?, req.y.? });
            const none = req.dx == 0 and req.dy == 0;
            try scroll(arena, req.dx, if (none) -300 else req.dy);
        },
        .type => {
            if (req.text.len == 0) return;
            try makeReady(arena, true);
            try write(arena, req.text);
        },
        .key => {
            const combo = desktop.parseCombo(if (req.combo.len > 0) req.combo else req.text) orelse return error.BadRequest;
            try makeReady(arena, true);
            loadKeys();
            if (wayland()) try portal.combo(arena, combo) else try x11.combo(arena, combo);
        },
        .list_windows => {
            try json.objectField("windows");
            try json.beginArray();
            for (try windows(arena)) |w| try json.write(.{ .app = w.app, .title = w.title, .active = w.active, .x = w.box.x, .y = w.box.y, .w = w.box.w, .h = w.box.h });
            try json.endArray();
        },
        .focus_window => {
            const op = std.meta.stringToEnum(win.Op, req.window_op) orelse return error.BadRequest;
            const app = if (req.app.len == 0 and req.title.len == 0) req.text else req.app;
            if (app.len == 0 and req.title.len == 0) return error.BadRequest;
            const w = win.pick(try others(arena), app, req.title) orelse return error.NotFound;
            try act(arena, w, op);
        },
        .focus_own => if (!wayland()) try x11.focusOwn(arena, req.title),
        // A Wayland app may not place a window over the others.
        .pointer => if (!wayland()) {
            const place: ?[2]f64 = if (req.x != null and req.y != null) .{ req.x.?, req.y.? } else null;
            _ = pointer.point(place, req.text, std.mem.eql(u8, req.window_op, "click"));
        },
        .hide_overlay => pointer.hide(),
        .capturing => pointer.capturing(std.mem.eql(u8, req.window_op, "on")),
    }
}

fn numbers(json: *desktop.Answer, fields: anytype) Failure!void {
    inline for (comptime std.meta.fieldNames(@TypeOf(fields))) |name| {
        try json.objectField(name);
        try json.write(@field(fields, name));
    }
}

fn wayland() bool {
    return sys.env("WAYLAND_DISPLAY") != null or std.mem.eql(u8, sys.env("XDG_SESSION_TYPE") orelse "", "wayland");
}

var keys_loaded = false;
fn loadKeys() void {
    if (keys_loaded) return;
    keys_loaded = true;
    keys.xkb = sys.load(keys.Xkb, &.{ "libxkbcommon.so.0", "libxkbcommon.so" });
}

/// Nothing stays pressed after an action, whatever went wrong in it.
fn letGo(arena: Allocator) void {
    if (wayland()) portal.release(arena) else x11.release();
}

/// All windows, Vouy's too. Without a compositor that tells, AT-SPI's.
fn windows(arena: Allocator) Failure![]Window {
    if (!wayland()) return x11.windows(arena);
    return compositor.windows(arena) orelse atspi.windows(arena);
}

fn others(arena: Allocator) Failure![]Window {
    const all = try windows(arena);
    var n: usize = 0;
    for (all) |w| if (!w.mine()) {
        all[n] = w;
        n += 1;
    };
    return all[0..n];
}

fn act(arena: Allocator, w: Window, op: win.Op) Failure!void {
    if (!wayland()) return x11.act(arena, w, op);
    if (op == .focus and w.active) return;
    return compositor.act(arena, w, op);
}

/// Kept a moment: on Wayland asking takes longer than most actions.
var screen_seen: win.Rect = .{};
var screen_until: i64 = 0;

fn screen(arena: Allocator) Failure!win.Rect {
    if (!wayland()) return x11.screen();
    if (sys.now() < screen_until) return screen_seen;
    screen_seen = compositor.screen(arena) orelse portal.screen() orelse return error.Unsupported;
    screen_until = sys.now() + 3000;
    return screen_seen;
}

fn scene(arena: Allocator, req: Request, json: *desktop.Answer) Failure!void {
    // Only the front window counts. Without a list, AT-SPI finds it.
    const list: ?[]Window = if (!wayland()) x11.windows(arena) catch null else compositor.windows(arena);
    const front = if (list) |l| win.front(l) else null;
    const s = try atspi.scene(arena, front, std.math.clamp(req.max_items, 1, 200));
    try json.objectField("app");
    try json.write(s.app);
    try json.objectField("title");
    try json.write(s.title);
    try json.objectField("elements");
    try json.write(s.elements);
}

/// Keys and clicks must land in the app the person works in, not in Vouy.
fn makeReady(arena: Allocator, typing: bool) Failure!void {
    // On Wayland this asks for the permission. Its dialog takes the focus, so
    // it comes first.
    if (wayland()) try portal.ready(arena) else try x11.ready();
    return bringFront(arena, typing);
}

fn bringFront(arena: Allocator, typing: bool) Failure!void {
    if (!wayland()) {
        if (!try x11.typingIntoOwn(arena)) return;
        const to = win.front(try x11.windows(arena)) orelse return if (typing) error.Refused;
        return x11.act(arena, to, .focus) catch |e| if (typing) e;
    }
    const list = compositor.windows(arena) orelse {
        if (!typing) return;
        // On GNOME Wayland the compositor does not report the active window.
        // Only refuse when AT-SPI confirms one of Vouy's own windows is active;
        // apps without AT-SPI (terminals, browsers, games) would otherwise be blocked.
        const a11y = atspi.windows(arena) catch return;
        for (a11y) |w| if (w.active and w.mine()) return error.Refused;
        return;
    };
    for (list) |w| if (w.active) {
        if (!w.mine()) return;
        break;
    };
    const to = win.front(list) orelse return if (typing) error.Refused;
    compositor.act(arena, to, .focus) catch |e| return if (typing) e;
    const end = sys.now() + 500;
    while (sys.now() < end) : (sys.sleep(15)) {
        const now = compositor.windows(arena) orelse return if (typing) error.Refused;
        for (now) |w| if (w.active and !w.mine()) return;
    }
    if (typing) return error.Refused;
}

const Button = enum { left, right, middle };

/// The place asked for, or where the control was when it was read.
fn target(req: Request) Failure![2]f64 {
    if (req.x != null and req.y != null) return .{ req.x.?, req.y.? };
    const at = atspi.placeOf(req.handle orelse return error.BadRequest) orelse return error.NotFound;
    return .{ @floatFromInt(at[0]), @floatFromInt(at[1]) };
}

fn move(arena: Allocator, at: [2]f64) Failure!void {
    if (wayland()) return portal.move(arena, at[0], at[1]);
    return x11.move(at[0], at[1]);
}

fn button(arena: Allocator, which: Button, down: bool) Failure!void {
    if (wayland()) return portal.button(arena, switch (which) {
        .left => .left,
        .right => .right,
        .middle => .middle,
    }, down);
    return x11.button(switch (which) {
        .left => 1,
        .middle => 2,
        .right => 3,
    }, down);
}

fn click(arena: Allocator, at: [2]f64, which: Button, times: usize) Failure!void {
    try move(arena, at);
    sys.sleep(15);
    for (0..times) |i| {
        if (i > 0) sys.sleep(60);
        try button(arena, which, true);
        sys.sleep(20);
        try button(arena, which, false);
    }
}

fn drag(arena: Allocator, from: [2]f64, to: [2]f64) Failure!void {
    try move(arena, from);
    sys.sleep(30);
    try button(arena, .left, true);
    sys.sleep(30);
    const steps = 12;
    for (1..steps + 1) |i| {
        const k = @as(f64, @floatFromInt(i)) / steps;
        try move(arena, .{ from[0] + (to[0] - from[0]) * k, from[1] + (to[1] - from[1]) * k });
        sys.sleep(15);
    }
    try button(arena, .left, false);
}

/// Pixels as turns of the wheel.
fn turns(pixels: f64) i32 {
    if (pixels == 0 or std.math.isNan(pixels)) return 0;
    const n: i32 = @intFromFloat(std.math.clamp(@floor(@abs(pixels) / 80), 1, 20));
    return if (pixels < 0) -n else n;
}

/// Less than 0 goes down, more than 0 goes right.
fn scroll(arena: Allocator, dx: f64, dy: f64) Failure!void {
    const down = -turns(dy);
    const right = turns(dx);
    if (wayland()) {
        if (down != 0) try portal.scroll(arena, false, down);
        if (right != 0) try portal.scroll(arena, true, right);
        return;
    }
    for ([_]struct { i32, c_uint, c_uint }{ .{ down, 5, 4 }, .{ right, 7, 6 } }) |way| for (0..@abs(way[0])) |_| {
        const wheel = if (way[0] > 0) way[1] else way[2];
        try x11.button(wheel, true);
        try x11.button(wheel, false);
        sys.sleep(4);
    };
}

fn write(arena: Allocator, text: []const u8) Failure!void {
    loadKeys();
    if (!wayland()) return x11.text(arena, text);
    // The portal only has the keys of the layout in use, so other letters go
    // into the field directly where the app allows it.
    for (text) |c| if (c >= 0x80) {
        const list = compositor.windows(arena);
        if (atspi.insert(arena, if (list) |l| win.front(l) else null, text) == .done) return;
        break;
    };
    return portal.text(arena, text);
}

fn openApp(arena: Allocator, name: []const u8) Failure!void {
    const wanted = std.mem.trim(u8, name, " \t\n");
    if (wanted.len == 0) return error.BadRequest;
    const app = apps.find(arena, wanted, false);
    // One that is open comes to the front.
    if (others(arena)) |list| {
        for (list) |w| if (w.app.len > 0 and (std.ascii.eqlIgnoreCase(w.app, wanted) or (app != null and (std.ascii.eqlIgnoreCase(w.app, app.?.id) or std.ascii.eqlIgnoreCase(w.app, app.?.class))))) {
            if (act(arena, w, .focus)) |_| return else |_| break;
        };
    } else |_| {}
    apps.open(arena, wanted, app) catch |e| return e;
}

fn openUrl(arena: Allocator, asked: []const u8) Failure!void {
    const url = std.mem.trim(u8, asked, " \t\r\n");
    if (!desktop.webAddress(url)) return error.BadRequest;
    try sys.start(arena, &.{ "xdg-open", url });
}

test "pixels become turns of the wheel" {
    try std.testing.expectEqual(-5, turns(-420));
    try std.testing.expectEqual(1, turns(3));
    try std.testing.expectEqual(20, turns(1e9));
    try std.testing.expectEqual(0, turns(0));
}

test {
    _ = apps;
    _ = atspi;
    _ = compositor;
    _ = keys;
    _ = pointer;
    _ = portal;
    _ = sys;
    _ = win;
    _ = x11;
}
