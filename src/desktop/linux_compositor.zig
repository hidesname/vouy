//! Windows and screens on Wayland, from the compositors that tell: Hyprland,
//! Sway and KDE. GNOME only tells where its screens are.

const std = @import("std");
const desktop = @import("desktop.zig");
const dbus = @import("linux_dbus.zig");
const atspi = @import("linux_atspi.zig");
const sys = @import("linux_sys.zig");
const win = @import("linux_window.zig");
const Allocator = std.mem.Allocator;
const Window = win.Window;
const Value = std.json.Value;
const c = std.c;

extern "c" fn socket(domain: c_int, kind: c_int, protocol: c_int) c_int;
extern "c" fn connect(fd: c_int, addr: *const anyopaque, len: c_uint) c_int;

pub const Kind = enum { hyprland, sway, kde, other };

pub fn kind() Kind {
    if (sys.env("HYPRLAND_INSTANCE_SIGNATURE") != null) return .hyprland;
    if (sys.env("SWAYSOCK") != null) return .sway;
    if (std.ascii.findIgnoreCase(sys.env("XDG_CURRENT_DESKTOP") orelse "", "kde") != null) return .kde;
    return .other;
}

/// Null where the compositor does not tell.
pub fn windows(arena: Allocator) ?[]Window {
    return switch (kind()) {
        .hyprland => hyprWindows(arena, hypr(arena, "j/clients") orelse return null) catch null,
        .sway => swayWindows(arena, sway(arena, 4, "") orelse return null) catch null,
        .kde => kdeWindows(arena, kwin(arena, kde_list) orelse return null) catch null,
        .other => null,
    };
}

pub fn act(arena: Allocator, w: Window, op: win.Op) desktop.Failure!void {
    switch (kind()) {
        .hyprland => {
            const focus = try std.fmt.allocPrint(arena, "dispatch focuswindow address:0x{x}", .{w.id});
            switch (op) {
                .focus => try hyprDo(arena, focus),
                .maximize => {
                    try hyprDo(arena, focus);
                    // This one turns it off when it is on.
                    if (!w.maximized) try hyprDo(arena, "dispatch fullscreen 1");
                },
                .close => try hyprDo(arena, try std.fmt.allocPrint(arena, "dispatch closewindow address:0x{x}", .{w.id})),
                .minimize => return error.Unsupported,
            }
        },
        .sway => {
            const what = switch (op) {
                .focus => "focus",
                .close => "kill",
                .minimize => "move scratchpad",
                .maximize => return error.Unsupported,
            };
            const answer = sway(arena, 0, try std.fmt.allocPrint(arena, "[con_id={d}] {s}", .{ w.id, what })) orelse return error.Refused;
            const v = json(arena, answer) orelse return error.Refused;
            if (v != .array or v.array.items.len == 0 or !truth(v.array.items[0], "success")) return error.Refused;
        },
        .kde => {
            const what = switch (op) {
                .focus => "w.minimized = false; workspace.activeWindow = w;",
                .maximize => "w.minimized = false; workspace.activeWindow = w; w.setMaximize(true, true);",
                .minimize => "w.minimized = true;",
                .close => "w.closeWindow();",
            };
            const body = try std.fmt.allocPrint(arena,
                \\var list = workspace.windowList ? workspace.windowList() : workspace.clientList();
                \\for (var i = 0; i < list.length; i++) {{ var w = list[i];
                \\  if (String(w.internalId) === {f}) {{ {s} return true; }} }}
                \\return false;
            , .{ std.json.fmt(w.key, .{}), what });
            const answer = kwin(arena, body) orelse return error.Refused;
            if (!std.mem.eql(u8, answer, "true")) return error.NotFound;
        },
        .other => return error.Unsupported,
    }
}

/// The main screen, in the pixels windows and clicks use.
pub fn screen(arena: Allocator) ?win.Rect {
    return switch (kind()) {
        .hyprland => hyprScreen(json(arena, hypr(arena, "j/monitors") orelse return null) orelse return null),
        .sway => swayScreen(json(arena, sway(arena, 3, "") orelse return null) orelse return null),
        .kde => box(json(arena, kwin(arena,
            \\var s = workspace.screenOrder ? workspace.screenOrder[0] : workspace.activeScreen;
            \\var g = s && s.geometry ? s.geometry : workspace.clientArea(5, workspace.activeWindow || workspace.activeClient);
            \\return {x: Math.round(g.x), y: Math.round(g.y), width: Math.round(g.width), height: Math.round(g.height)};
        ) orelse return null) orelse return null),
        .other => mutterScreen(),
    };
}

fn json(arena: Allocator, text: []const u8) ?Value {
    return std.json.parseFromSliceLeaky(Value, arena, text, .{}) catch null;
}

fn field(v: Value, name: []const u8) Value {
    return if (v == .object) v.object.get(name) orelse .null else .null;
}

fn string(v: Value, name: []const u8) []const u8 {
    const f = field(v, name);
    return if (f == .string) f.string else "";
}

fn whole(v: Value) i64 {
    return switch (v) {
        .integer => |i| i,
        .float => |f| if (@abs(f) < 1e15) @intFromFloat(@round(f)) else 0,
        .bool => |b| @intFromBool(b),
        else => 0,
    };
}

fn small(v: Value) i32 {
    return std.math.cast(i32, whole(v)) orelse 0;
}

fn truth(v: Value, name: []const u8) bool {
    return whole(field(v, name)) != 0;
}

fn item(v: Value, i: usize) Value {
    return if (v == .array and i < v.array.items.len) v.array.items[i] else .null;
}

fn box(v: Value) ?win.Rect {
    const r: win.Rect = .{ .x = small(field(v, "x")), .y = small(field(v, "y")), .w = small(field(v, "width")), .h = small(field(v, "height")) };
    return if (r.w > 0 and r.h > 0) r else null;
}

// Sockets of Hyprland and Sway.

fn dial(path: []const u8) ?c_int {
    var addr: extern struct { family: u16 = 1, path: [108]u8 = @splat(0) } = .{};
    if (path.len >= addr.path.len) return null;
    @memcpy(addr.path[0..path.len], path);
    const fd = socket(1, 1, 0);
    if (fd < 0) return null;
    _ = c.fcntl(fd, 2, @as(c_int, 1)); // FD_CLOEXEC
    if (connect(fd, &addr, @sizeOf(@TypeOf(addr))) != 0) {
        _ = c.close(fd);
        return null;
    }
    return fd;
}

fn send(fd: c_int, bytes: []const u8) bool {
    var at: usize = 0;
    while (at < bytes.len) {
        const n = c.write(fd, bytes[at..].ptr, bytes.len - at);
        if (n <= 0) return false;
        at += @intCast(n);
    }
    return true;
}

/// Reads until the other side closes, or until `most` bytes came.
fn receive(arena: Allocator, fd: c_int, most: usize) ?[]u8 {
    var out: std.ArrayList(u8) = .empty;
    const end = sys.now() + 1000;
    while (out.items.len < most) {
        var one = [_]c.pollfd{.{ .fd = fd, .events = 1, .revents = 0 }};
        const left = end - sys.now();
        if (left <= 0 or c.poll(&one, 1, @intCast(left)) <= 0) return null;
        out.ensureUnusedCapacity(arena, 16 * 1024) catch return null;
        const room = out.unusedCapacitySlice();
        const n = c.read(fd, room.ptr, @min(room.len, most - out.items.len));
        if (n < 0) return null;
        if (n == 0) break;
        out.items.len += @intCast(n);
    }
    return out.items;
}

fn hypr(arena: Allocator, what: []const u8) ?[]u8 {
    const mark = sys.env("HYPRLAND_INSTANCE_SIGNATURE") orelse return null;
    const run = sys.env("XDG_RUNTIME_DIR") orelse "/tmp";
    const fd = dial(std.fmt.allocPrint(arena, "{s}/hypr/{s}/.socket.sock", .{ run, mark }) catch return null) orelse
        dial(std.fmt.allocPrint(arena, "/tmp/hypr/{s}/.socket.sock", .{mark}) catch return null) orelse return null;
    defer _ = c.close(fd);
    if (!send(fd, what)) return null;
    return receive(arena, fd, 8 << 20);
}

fn hyprDo(arena: Allocator, what: []const u8) desktop.Failure!void {
    const answer = hypr(arena, what) orelse return error.Refused;
    if (!std.mem.startsWith(u8, answer, "ok")) return error.Refused;
}

fn hyprWindows(arena: Allocator, text: []const u8) ![]Window {
    const all = json(arena, text) orelse return error.Refused;
    if (all != .array) return error.Refused;
    var out: std.ArrayList(Window) = .empty;
    var order: std.ArrayList(i64) = .empty;
    for (all.array.items) |v| {
        if (field(v, "mapped") == .bool and !truth(v, "mapped")) continue;
        const last = whole(field(v, "focusHistoryID"));
        const at = field(v, "at");
        const size = field(v, "size");
        const r: win.Rect = .{ .x = small(item(at, 0)), .y = small(item(at, 1)), .w = small(item(size, 0)), .h = small(item(size, 1)) };
        // The one used last comes first.
        var i: usize = 0;
        while (i < order.items.len and order.items[i] <= last) i += 1;
        try order.insert(arena, i, last);
        try out.insert(arena, i, .{
            .id = std.fmt.parseInt(u64, string(v, "address"), 0) catch 0,
            .app = string(v, "class"),
            .title = string(v, "title"),
            .pid = small(field(v, "pid")),
            .active = last == 0,
            .away = truth(v, "hidden"),
            .maximized = truth(v, "fullscreen"),
            .box = r,
            .left = r.x,
            .top = r.y,
        });
    }
    return out.items;
}

fn hyprScreen(all: Value) ?win.Rect {
    var chosen: Value = item(all, 0);
    if (all == .array) for (all.array.items) |v| if (whole(field(v, "id")) == 0) {
        chosen = v;
    };
    var r = box(chosen) orelse return null;
    const s = field(chosen, "scale");
    const scale: f64 = switch (s) {
        .float => |f| f,
        .integer => |i| @floatFromInt(i),
        else => 1,
    };
    if (@mod(whole(field(chosen, "transform")), 2) == 1) std.mem.swap(i32, &r.w, &r.h);
    if (scale > 0) {
        r.w = std.math.lossyCast(i32, @round(@as(f64, @floatFromInt(r.w)) / scale));
        r.h = std.math.lossyCast(i32, @round(@as(f64, @floatFromInt(r.h)) / scale));
    }
    return r;
}

fn swayFrame(arena: Allocator, what: u32, body: []const u8) ![]u8 {
    return std.mem.concat(arena, u8, &.{ "i3-ipc", std.mem.asBytes(&@as(u32, @intCast(body.len))), std.mem.asBytes(&what), body });
}

fn sway(arena: Allocator, what: u32, body: []const u8) ?[]u8 {
    const fd = dial(sys.env("SWAYSOCK") orelse return null) orelse return null;
    defer _ = c.close(fd);
    if (!send(fd, swayFrame(arena, what, body) catch return null)) return null;
    const head = receive(arena, fd, 14) orelse return null;
    if (head.len < 14 or !std.mem.startsWith(u8, head, "i3-ipc")) return null;
    const len = std.mem.bytesToValue(u32, head[6..10]);
    if (len > 32 << 20) return null;
    return receive(arena, fd, len);
}

fn swayWindows(arena: Allocator, text: []const u8) ![]Window {
    var out: std.ArrayList(Window) = .empty;
    try swayWalk(arena, json(arena, text) orelse return error.Refused, &out, 0);
    return out.items;
}

fn swayWalk(arena: Allocator, v: Value, out: *std.ArrayList(Window), depth: usize) !void {
    if (depth > 64) return;
    const old = field(v, "window_properties");
    if (field(v, "pid") != .null and (field(v, "app_id") == .string or old == .object)) {
        const r = box(field(v, "rect")) orelse win.Rect{};
        const inner = field(v, "window_rect");
        const w: Window = .{
            .id = @intCast(@max(0, whole(field(v, "id")))),
            .app = if (field(v, "app_id") == .string) string(v, "app_id") else string(old, "class"),
            .title = string(v, "name"),
            .pid = small(field(v, "pid")),
            .active = truth(v, "focused"),
            .away = field(v, "visible") == .bool and !truth(v, "visible"),
            .box = r,
            .left = r.x +| small(field(inner, "x")),
            .top = r.y +| small(field(inner, "y")),
        };
        try out.append(arena, w);
    }
    for ([_][]const u8{ "floating_nodes", "nodes" }) |name| {
        const kids = field(v, name);
        if (kids == .array) for (kids.array.items) |k| try swayWalk(arena, k, out, depth + 1);
    }
}

fn swayScreen(all: Value) ?win.Rect {
    if (all != .array) return null;
    for ([_][]const u8{ "primary", "focused", "active" }) |which| {
        for (all.array.items) |v| if (truth(v, which)) if (box(field(v, "rect"))) |r| return r;
    }
    return null;
}

// KDE answers through a small script that calls us back.

const kde_list =
    \\var list = workspace.stackingOrder || (workspace.windowList ? workspace.windowList() : workspace.clientList());
    \\var on = workspace.activeWindow || workspace.activeClient;
    \\var out = [];
    \\for (var i = list.length - 1; i >= 0; i--) {
    \\  var w = list[i];
    \\  if (!w || w.skipTaskbar || w.specialWindow) continue;
    \\  var g = w.frameGeometry || w.geometry, k = w.clientGeometry || g;
    \\  out.push({key: String(w.internalId), title: String(w.caption || ""), app: String(w.resourceClass || w.resourceName || ""),
    \\    pid: Number(w.pid || 0), active: on === w, away: Boolean(w.minimized), left: Math.round(k.x), top: Math.round(k.y),
    \\    x: Math.round(g.x), y: Math.round(g.y), width: Math.round(g.width), height: Math.round(g.height)});
    \\}
    \\return out;
;

fn kdeWindows(arena: Allocator, text: []const u8) ![]Window {
    const all = json(arena, text) orelse return error.Refused;
    if (all != .array) return error.Refused;
    const out = try arena.alloc(Window, all.array.items.len);
    for (all.array.items, out) |v, *w| w.* = .{
        .key = string(v, "key"),
        .app = string(v, "app"),
        .title = string(v, "title"),
        .pid = small(field(v, "pid")),
        .active = truth(v, "active"),
        .away = truth(v, "away"),
        .box = box(v) orelse .{},
        .left = small(field(v, "left")),
        .top = small(field(v, "top")),
    };
    return out;
}

var scripts: u32 = 0;

/// Runs a function body in KWin and returns what it returns, as JSON.
fn kwin(arena: Allocator, body: []const u8) ?[]const u8 {
    return kwinRun(arena, body) catch null;
}

fn kwinRun(arena: Allocator, body: []const u8) !?[]const u8 {
    const bus = atspi.sessionBus() orelse return null;
    bus.forget(); // Answers that came too late.
    scripts +%= 1;
    const name = try std.fmt.allocPrintSentinel(arena, "vouy_{d}_{d}", .{ c.getpid(), scripts }, 0);
    const back = try std.fmt.allocPrintSentinel(arena, "/vouy/{s}", .{name}, 0);
    const run = sys.env("XDG_RUNTIME_DIR") orelse return null;
    const file = try std.fmt.allocPrintSentinel(arena, "{s}/{s}.js", .{ run, name }, 0);
    try sys.writePrivate(arena, file, try std.fmt.allocPrint(arena,
        \\var out = (function () {{ {s} }})();
        \\callDBus("{s}", "{s}", "uy.vo.Vouy", "Answer", JSON.stringify(out));
        \\
    , .{ body, bus.name(), back }));
    defer sys.deleteFile(file);
    const scripting = "org.kde.kwin.Scripting";
    const loaded = bus.one(try dbus.method("org.kde.KWin", "/Scripting", scripting, "loadScript", &.{ .{ .s = file }, .{ .s = name } }), 1000);
    defer if (loaded) |m| dbus.free(m);
    if (dbus.read(loaded) == null) return null;
    defer if (dbus.method("org.kde.KWin", "/Scripting", scripting, "unloadScript", &.{.{ .s = name }})) |m| {
        if (bus.one(m, 500)) |a| dbus.free(a);
    } else |_| {};
    if (bus.one(try dbus.method("org.kde.KWin", "/Scripting", scripting, "start", &.{}), 1000)) |m| dbus.free(m);
    const answer = bus.await("Answer", &.{back}, 1000) orelse return null;
    defer dbus.free(answer);
    var it = dbus.read(answer) orelse return null;
    return try arena.dupe(u8, it.text());
}

// GNOME

fn mutterScreen() ?win.Rect {
    const bus = atspi.sessionBus() orelse return null;
    const call = dbus.method("org.gnome.Mutter.DisplayConfig", "/org/gnome/Mutter/DisplayConfig", "org.gnome.Mutter.DisplayConfig", "GetCurrentState", &.{}) catch return null;
    const answer = bus.one(call, 1000) orelse return null;
    defer dbus.free(answer);
    var it = dbus.read(answer) orelse return null;
    if (!it.next()) return null;
    var monitors = it;
    if (!it.next() or it.kind() != 'a') return null;
    var places = it.inside();
    // 2 means a scaled screen keeps its own pixels.
    var physical = false;
    if (it.next()) if (it.get("layout-mode")) |v| {
        var mode = v;
        physical = mode.number() == 2;
    };
    var chosen: ?win.Rect = null;
    while (places.kind() == 'r') {
        var p = places.inside();
        const x = p.int(i32) orelse return null;
        _ = p.next();
        const y = p.int(i32) orelse return null;
        _ = p.next();
        const scale = p.number() orelse 1;
        _ = p.next();
        const turn = p.number() orelse 0;
        _ = p.next();
        const primary = (p.number() orelse 0) != 0;
        _ = p.next();
        if (chosen == null or primary) {
            if (p.kind() != 'a') return null;
            var shown = p.inside();
            if (shown.kind() == 'r') {
                var first = shown.inside();
                if (modeOf(&monitors, first.text())) |size| {
                    const by = if (physical or scale <= 0) 1 else scale;
                    var w = size[0] / by;
                    var h = size[1] / by;
                    if (@mod(turn, 2) == 1) std.mem.swap(f64, &w, &h);
                    chosen = .{ .x = x, .y = y, .w = std.math.lossyCast(i32, @round(w)), .h = std.math.lossyCast(i32, @round(h)) };
                }
            }
        }
        if (!places.next()) break;
    }
    return chosen;
}

/// The size of the mode a monitor runs in now.
fn modeOf(monitors: *dbus.Iter, connector: []const u8) ?[2]f64 {
    if (monitors.kind() != 'a') return null;
    var list = monitors.inside();
    while (list.kind() == 'r') {
        var one = list.inside();
        var id = one.inside();
        if (std.mem.eql(u8, id.text(), connector) and one.next() and one.kind() == 'a') {
            var modes = one.inside();
            while (modes.kind() == 'r') {
                var mode = modes.inside();
                _ = mode.next();
                const w = mode.number() orelse return null;
                _ = mode.next();
                const h = mode.number() orelse return null;
                for (0..4) |_| _ = mode.next();
                if (mode.get("is-current")) |v| {
                    var now = v;
                    if ((now.number() orelse 0) != 0) return .{ w, h };
                }
                if (!modes.next()) break;
            }
        }
        if (!list.next()) break;
    }
    return null;
}

const t = std.testing;

test "hyprland's windows start with the one in use" {
    var a = std.heap.ArenaAllocator.init(t.allocator);
    defer a.deinit();
    const list = try hyprWindows(a.allocator(),
        \\[{"address":"0x5a1","mapped":true,"hidden":false,"at":[10,20],"size":[300,400],"class":"kitty","title":"sh","pid":7,"focusHistoryID":1,"fullscreen":0},
        \\ {"address":"0x5a2","mapped":true,"at":[0,0],"size":[5,5],"class":"firefox","title":"Home","pid":8,"focusHistoryID":0,"fullscreen":1}]
    );
    try t.expectEqual(2, list.len);
    try t.expectEqualStrings("firefox", list[0].app);
    try t.expect(list[0].active and list[0].maximized and !list[1].active);
    try t.expectEqual(0x5a1, list[1].id);
    try t.expectEqual(win.Rect{ .x = 10, .y = 20, .w = 300, .h = 400 }, list[1].box);
    try t.expectError(error.Refused, hyprWindows(a.allocator(), "unknown request"));
}

test "a turned and scaled hyprland screen" {
    var a = std.heap.ArenaAllocator.init(t.allocator);
    defer a.deinit();
    const v = json(a.allocator(), "[{\"id\":1,\"x\":9,\"width\":1,\"height\":1},{\"id\":0,\"x\":0,\"y\":0,\"width\":3840,\"height\":2160,\"scale\":1.5,\"transform\":1}]").?;
    try t.expectEqual(win.Rect{ .w = 1440, .h = 2560 }, hyprScreen(v).?);
}

test "sway's tree and its messages" {
    var a = std.heap.ArenaAllocator.init(t.allocator);
    defer a.deinit();
    const list = try swayWindows(a.allocator(),
        \\{"id":1,"nodes":[{"id":4,"pid":9,"app_id":"foot","name":"sh","focused":false,"visible":false,"rect":{"x":0,"y":0,"width":9,"height":9}}],
        \\ "floating_nodes":[{"id":5,"pid":10,"app_id":null,"window_properties":{"class":"Gimp"},"name":"G","focused":true,"visible":true,
        \\ "rect":{"x":5,"y":6,"width":7,"height":8},"window_rect":{"x":2,"y":3,"width":3,"height":3}}]}
    );
    try t.expectEqual(2, list.len);
    try t.expectEqualStrings("Gimp", list[0].app);
    try t.expect(list[0].active and list[1].away);
    try t.expectEqual(7, list[0].left);
    const f = try swayFrame(a.allocator(), 4, "ab");
    try t.expectEqualStrings("i3-ipc", f[0..6]);
    try t.expectEqual(16, f.len);
}
