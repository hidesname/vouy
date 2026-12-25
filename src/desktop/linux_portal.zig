//! Mouse and keys on Wayland, through the desktop's RemoteDesktop portal. The
//! person allows it once in the desktop's own dialog.

const std = @import("std");
const desktop = @import("desktop.zig");
const dbus = @import("linux_dbus.zig");
const atspi = @import("linux_atspi.zig");
const keys = @import("linux_keys.zig");
const sys = @import("linux_sys.zig");
const win = @import("linux_window.zig");
const Allocator = std.mem.Allocator;

const service = "org.freedesktop.portal.Desktop";
const object = "/org/freedesktop/portal/desktop";
const remote = "org.freedesktop.portal.RemoteDesktop";

pub const Button = enum(i32) { left = 272, right = 273, middle = 274 };

const Stream = struct { id: u32, box: win.Rect };

const Session = struct {
    path: [256:0]u8 = @splat(0),
    len: usize = 0,
    /// The connection it belongs to. A new connection needs a new session.
    owner: *dbus.Conn,
    stream: ?Stream = null,
};
var session: ?Session = null;
var matched: ?*dbus.Conn = null;
var count: u32 = 0;

/// What is down now, so nothing stays down when a call fails.
var down_keys: [8]u32 = undefined;
var down_key_count: usize = 0;
var down_button: ?Button = null;

fn tokenFile(arena: Allocator) ![]const u8 {
    return std.fmt.allocPrint(arena, "{s}/.vouy/cu_portal_token", .{sys.env("HOME") orelse return error.OutOfMemory});
}

/// The path of the answer to a request, known before it is made.
fn requestPath(arena: Allocator, name: []const u8, token: []const u8) ![]const u8 {
    const own = try arena.dupe(u8, std.mem.trimStart(u8, name, ":"));
    std.mem.replaceScalar(u8, own, '.', '_');
    return std.fmt.allocPrint(arena, "/org/freedesktop/portal/desktop/request/{s}/{s}", .{ own, token });
}

const Outcome = struct {
    message: *dbus.Msg,
    results: dbus.Iter,

    fn done(o: Outcome) void {
        dbus.free(o.message);
    }
};

/// Makes a request and waits for its answer, which may be a person's.
fn request(arena: Allocator, bus: *dbus.Bus, interface: [*:0]const u8, name: [*:0]const u8, args: []const dbus.Arg, options: []const dbus.Option, ms: i64) desktop.Failure!Outcome {
    count +%= 1;
    const token = try std.fmt.allocPrintSentinel(arena, "vouy{d}_{d}", .{ std.c.getpid(), count }, 0);
    const expected = requestPath(arena, bus.name(), token) catch return error.OutOfMemory;
    const own = try std.mem.concat(arena, dbus.Option, &.{ &.{.{ "handle_token", .{ .s = token } }}, options });
    const all = try std.mem.concat(arena, dbus.Arg, &.{ args, &.{.{ .options = own }} });
    const answer = bus.one(try dbus.method(service, object, interface, name, all), 8000) orelse return error.Refused;
    defer dbus.free(answer);
    var it = dbus.read(answer) orelse return error.Unsupported;
    const message = bus.await("Response", &.{ expected, it.text() }, ms) orelse return error.NotAllowed;
    errdefer dbus.free(message);
    var body = dbus.read(message) orelse return error.Refused;
    const code = body.number() orelse 2;
    if (code != 0) return error.NotAllowed;
    _ = body.next();
    return .{ .message = message, .results = body };
}

fn readStream(results: *dbus.Iter) ?Stream {
    var list = results.get("streams") orelse return null;
    if (list.kind() != 'a') return null;
    var first = list.inside();
    if (first.kind() != 'r') return null;
    var pair = first.inside();
    var stream: Stream = .{ .id = pair.int(u32) orelse return null, .box = .{} };
    if (!pair.next()) return stream;
    if (pair.get("size")) |s| if (two(s)) |v| {
        stream.box.w = v[0];
        stream.box.h = v[1];
    };
    if (pair.get("position")) |p| if (two(p)) |v| {
        stream.box.x = v[0];
        stream.box.y = v[1];
    };
    return stream;
}

fn two(value: dbus.Iter) ?[2]i32 {
    var it = value;
    if (it.kind() != 'r') return null;
    var pair = it.inside();
    const a = pair.int(i32) orelse return null;
    if (!pair.next()) return null;
    return .{ a, pair.int(i32) orelse return null };
}

/// The session, asking the person for it when there is none.
fn open(arena: Allocator) desktop.Failure!*dbus.Bus {
    const bus = atspi.sessionBus() orelse return error.Unsupported;
    if (session) |s| if (s.owner == bus.conn) return bus;
    session = null;
    if (matched != bus.conn) {
        bus.match("type='signal',interface='org.freedesktop.portal.Request',member='Response'");
        matched = bus.conn;
    }
    bus.forget();

    count +%= 1;
    const token = try std.fmt.allocPrintSentinel(arena, "vouy_s{d}_{d}", .{ std.c.getpid(), count }, 0);
    var made: Session = .{ .owner = bus.conn };
    {
        var out = try request(arena, bus, remote, "CreateSession", &.{}, &.{.{ "session_handle_token", .{ .s = token } }}, 8000);
        defer out.done();
        var handle = out.results.get("session_handle") orelse return error.Refused;
        const path = handle.text();
        if (path.len == 0 or path.len >= made.path.len or path[0] != '/') return error.Refused;
        @memcpy(made.path[0..path.len], path);
        made.len = path.len;
    }
    const self: dbus.Arg = .{ .o = made.path[0..made.len :0] };
    errdefer end(bus, made.path[0..made.len :0]);

    const file = tokenFile(arena) catch return error.Refused;
    const saved = std.mem.trim(u8, sys.readFile(arena, file, 4096) orelse "", " \t\r\n");
    const known = try arena.dupeSentinel(u8, if (std.unicode.utf8ValidateSlice(saved) and std.mem.findScalar(u8, saved, 0) == null) saved else "", 0);
    const options = [_]dbus.Option{
        .{ "types", .{ .u = 3 } }, // Keyboard and pointer.
        .{ "persist_mode", .{ .u = 2 } },
        .{ "restore_token", .{ .s = known } },
    };
    (try request(arena, bus, remote, "SelectDevices", &.{self}, options[0..if (known.len > 0) 3 else 2], 8000)).done();
    // Places on the screen need a stream of it. The token above covers this
    // too: portals refuse one here in a remote desktop session.
    if (request(arena, bus, "org.freedesktop.portal.ScreenCast", "SelectSources", &.{self}, &.{
        .{ "types", .{ .u = 1 } },
        .{ "multiple", .{ .b = false } },
        .{ "cursor_mode", .{ .u = 2 } },
    }, 8000)) |out| out.done() else |_| {}
    var started = request(arena, bus, remote, "Start", &.{ self, .{ .s = "" } }, &.{}, 45_000) catch |e| {
        // The person said no, or the saved permission is worth nothing.
        if (e == error.NotAllowed) sys.deleteFile(file);
        return e;
    };
    defer started.done();
    if (started.results.get("restore_token")) |v| {
        var it = v;
        if (it.text().len > 0) sys.writePrivate(arena, file, it.text()) catch {};
    }
    made.stream = readStream(&started.results);
    session = made;
    return bus;
}

/// The desktop lets go of everything when a session ends.
fn end(bus: *dbus.Bus, path: [:0]const u8) void {
    const m = dbus.method(service, path, "org.freedesktop.portal.Session", "Close", &.{}) catch return;
    if (bus.one(m, 500)) |a| dbus.free(a);
}

/// The part of the desktop the portal can point at, when a session is open.
pub fn screen() ?win.Rect {
    const s = session orelse return null;
    const stream = s.stream orelse return null;
    return if (stream.box.w > 0) stream.box else null;
}

/// Asks for the permission, if there is none, before anything is pressed.
pub fn ready(arena: Allocator) desktop.Failure!void {
    _ = try open(arena);
}

fn notify(arena: Allocator, name: [*:0]const u8, args: []const dbus.Arg) desktop.Failure!void {
    const bus = try open(arena);
    const s = &session.?;
    const all = try std.mem.concat(arena, dbus.Arg, &.{ &.{ .{ .o = s.path[0..s.len :0] }, .{ .options = &.{} } }, args });
    const answer = bus.one(try dbus.method(service, object, remote, name, all), 2000);
    defer if (answer) |a| dbus.free(a);
    if (answer == null or dbus.failed(answer)) {
        // The person or the desktop ended the session. The next call asks.
        end(bus, s.path[0..s.len :0]);
        session = null;
        return error.Refused;
    }
}

pub fn move(arena: Allocator, x: f64, y: f64) desktop.Failure!void {
    _ = try open(arena);
    if (session.?.stream) |s| {
        var px = @max(0, x - @as(f64, @floatFromInt(s.box.x)));
        var py = @max(0, y - @as(f64, @floatFromInt(s.box.y)));
        if (s.box.w > 0) px = @min(px, @as(f64, @floatFromInt(s.box.w - 1)));
        if (s.box.h > 0) py = @min(py, @as(f64, @floatFromInt(s.box.h - 1)));
        return notify(arena, "NotifyPointerMotionAbsolute", &.{ .{ .u = s.id }, .{ .d = px }, .{ .d = py } });
    }
    // Without a stream: into the corner, then from there.
    try notify(arena, "NotifyPointerMotion", &.{ .{ .d = -10000 }, .{ .d = -10000 } });
    try notify(arena, "NotifyPointerMotion", &.{ .{ .d = x }, .{ .d = y } });
}

pub fn button(arena: Allocator, b: Button, down: bool) desktop.Failure!void {
    if (down) down_button = b;
    try notify(arena, "NotifyPointerButton", &.{ .{ .i = @backingInt(b) }, .{ .u = @intFromBool(down) } });
    if (!down) down_button = null;
}

pub fn scroll(arena: Allocator, sideways: bool, steps: i32) desktop.Failure!void {
    return notify(arena, "NotifyPointerAxisDiscrete", &.{ .{ .u = @intFromBool(sideways) }, .{ .i = steps } });
}

pub fn key(arena: Allocator, sym: u32, down: bool) desktop.Failure!void {
    if (down and down_key_count < down_keys.len) {
        down_keys[down_key_count] = sym;
        down_key_count += 1;
    }
    try notify(arena, "NotifyKeyboardKeysym", &.{ .{ .i = @intCast(sym) }, .{ .u = @intFromBool(down) } });
    if (!down) for (down_keys[0..down_key_count], 0..) |k, i| if (k == sym) {
        down_key_count -= 1;
        std.mem.copyForwards(u32, down_keys[i..down_key_count], down_keys[i + 1 .. down_key_count + 1]);
        break;
    };
}

/// Lets go of everything that is still down. Ending the session does so too.
pub fn release(arena: Allocator) void {
    const some = down_keys;
    var n = down_key_count;
    down_key_count = 0;
    const b = down_button;
    down_button = null;
    if (session == null) return;
    while (n > 0) {
        n -= 1;
        key(arena, some[n], false) catch return;
    }
    if (b) |one| button(arena, one, false) catch return;
}

pub fn combo(arena: Allocator, c: desktop.Combo) desktop.Failure!void {
    var syms: [5]u32 = undefined;
    var n: usize = 0;
    for ([_]struct { bool, u32 }{ .{ c.mods.ctrl, keys.ctrl }, .{ c.mods.shift, keys.shift }, .{ c.mods.alt, keys.alt }, .{ c.mods.super, keys.super } }) |m| if (m[0]) {
        syms[n] = m[1];
        n += 1;
    };
    syms[n] = keys.of(c.key);
    n += 1;
    defer release(arena);
    for (syms[0..n]) |s| {
        try key(arena, s, true);
        sys.sleep(8);
    }
    while (n > 0) {
        n -= 1;
        try key(arena, syms[n], false);
    }
}

pub fn text(arena: Allocator, what: []const u8) desktop.Failure!void {
    defer release(arena);
    var it = (std.unicode.Utf8View.init(what) catch return error.BadRequest).iterator();
    while (it.nextCodepoint()) |c| {
        if (c == '\r') continue;
        const sym = keys.fromChar(c);
        try key(arena, sym, true);
        try key(arena, sym, false);
        sys.sleep(2);
    }
}

test "the answer's path is known before the request" {
    var a = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer a.deinit();
    try std.testing.expectEqualStrings("/org/freedesktop/portal/desktop/request/1_42/vouy7", try requestPath(a.allocator(), ":1.42", "vouy7"));
}
