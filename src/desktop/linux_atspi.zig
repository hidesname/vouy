//! Reads and presses controls through AT-SPI, the accessibility bus.

const std = @import("std");
const desktop = @import("desktop.zig");
const dbus = @import("linux_dbus.zig");
const sys = @import("linux_sys.zig");
const win = @import("linux_window.zig");
const Allocator = std.mem.Allocator;
const Window = win.Window;

const accessible = "org.a11y.atspi.Accessible";
const root = "/org/a11y/atspi/accessible/root";

/// Reading may take this long in all.
const budget = 400;
/// An app that says nothing for this long has hung.
const quiet = 150;
const most_nodes = 4000;

const state = struct {
    const active = 1;
    const focused = 12;
    const showing = 25;
};

/// The roles worth reporting, by their AT-SPI number.
const Role = enum(u32) {
    check_box = 7,
    combo_box = 11,
    frame = 23,
    label = 29,
    list_item = 32,
    menu_item = 35,
    page_tab = 37,
    password_text = 40,
    push_button = 43,
    radio_button = 44,
    slider = 51,
    table_cell = 56,
    text = 61,
    toggle_button = 62,
    entry = 79,
    heading = 83,
    link = 88,
    tree_item = 91,
    _,

    fn word(r: Role) ?[]const u8 {
        return switch (r) {
            .check_box => "check box",
            .combo_box => "combo box",
            .label, .heading => "statictext",
            .list_item => "list item",
            .menu_item => "menu item",
            .page_tab => "page tab",
            .password_text => "password text",
            .push_button => "push button",
            .radio_button => "radio button",
            .slider => "slider",
            .table_cell => "table cell",
            .text => "text",
            .toggle_button => "toggle button",
            .entry => "entry",
            .link => "link",
            .tree_item => "tree item",
            else => null,
        };
    }

    fn plain(r: Role) bool {
        return r == .label or r == .heading;
    }

    fn field(r: Role) bool {
        return r == .entry or r == .text;
    }
};

const Node = struct { bus: [:0]const u8, path: [:0]const u8 };

pub const Element = struct {
    role: []const u8,
    name: []const u8,
    value: []const u8,
    focused: bool,
    cx: i32,
    cy: i32,
    handle: u64,
};

pub const Scene = struct { app: []const u8 = "", title: []const u8 = "", elements: []const Element = &.{} };

var session: ?dbus.Bus = null;
var bus: ?dbus.Bus = null;

/// Controls of the last scenes, so one can be pressed by its number.
const Held = struct { handle: u64 = 0, role: Role = .label, cx: i32 = 0, cy: i32 = 0, bus: [40:0]u8 = @splat(0), path: [216:0]u8 = @splat(0) };
var held: [1024]Held = @splat(.{});
var next_handle: u64 = 1;

/// The session bus, shared by everything in the driver that needs it.
pub fn sessionBus() ?*dbus.Bus {
    if (session) |*s| {
        if (s.alive()) return s;
        s.close();
        session = null;
    }
    session = dbus.Bus.session() orelse return null;
    return &session.?;
}

fn connect() desktop.Failure!*dbus.Bus {
    if (bus) |*b| {
        if (b.alive()) return b;
        b.close();
        bus = null;
    }
    const s = sessionBus() orelse return error.Unsupported;
    const answer = s.one(try dbus.method("org.a11y.Bus", "/org/a11y/bus", "org.a11y.Bus", "GetAddress", &.{}), 2000) orelse return error.Unsupported;
    defer dbus.free(answer);
    var it = dbus.read(answer) orelse return error.Unsupported;
    const address = it.text();
    if (address.len == 0) return error.Unsupported;
    // The text ends in a zero inside the message.
    bus = dbus.Bus.at(address.ptr[0..address.len :0]) orelse return error.Unsupported;
    return &bus.?;
}

/// An `a(so)` or a `(so)`: the bus name and path of controls.
fn nodes(arena: Allocator, answer: ?*dbus.Msg, most: usize, out: *std.ArrayList(Node)) error{OutOfMemory}!void {
    var it = dbus.read(answer) orelse return;
    var list = if (it.kind() == 'a') it.inside() else it;
    var n: usize = 0;
    while (list.kind() == 'r' and n < most) : (n += 1) {
        var pair = list.inside();
        const name = pair.text();
        if (pair.next()) {
            const at = pair.text();
            if (name.len > 0 and at.len > 0 and !std.mem.endsWith(u8, at, "/null")) {
                try out.append(arena, .{ .bus = try arena.dupeSentinel(u8, name, 0), .path = try arena.dupeSentinel(u8, at, 0) });
            }
        }
        if (!list.next()) break;
    }
}

fn get(n: Node, name: [:0]const u8) error{OutOfMemory}!*dbus.Msg {
    return dbus.property(n.bus, n.path, accessible, name);
}

fn ask(n: Node, name: [*:0]const u8, args: []const dbus.Arg) error{OutOfMemory}!*dbus.Msg {
    return dbus.method(n.bus, n.path, accessible, name, args);
}

fn states(answer: ?*dbus.Msg) u64 {
    var it = dbus.read(answer) orelse return 0;
    if (it.kind() != 'a') return 0;
    var list = it.inside();
    const low: u64 = list.int(u32) orelse return 0;
    if (!list.next()) return low;
    return low | @as(u64, list.int(u32) orelse 0) << 32;
}

fn on(set: u64, bit: u6) bool {
    return set >> bit & 1 == 1;
}

fn textOf(answer: ?*dbus.Msg) []const u8 {
    var it = dbus.read(answer) orelse return "";
    return std.mem.trim(u8, it.text(), " \t\r\n");
}

fn numberOf(answer: ?*dbus.Msg) ?f64 {
    var it = dbus.read(answer) orelse return null;
    return it.number();
}

fn extents(answer: ?*dbus.Msg) ?win.Rect {
    var it = dbus.read(answer) orelse return null;
    if (it.kind() != 'r') return null;
    var four = it.inside();
    var v: [4]i32 = @splat(0);
    for (&v) |*one| {
        one.* = four.int(i32) orelse return null;
        _ = four.next();
    }
    return .{ .x = v[0], .y = v[1], .w = v[2], .h = v[3] };
}

/// Cuts after whole characters.
fn clip(text: []const u8, most: usize) []const u8 {
    var it = (std.unicode.Utf8View.init(text) catch return "").iterator();
    for (0..most) |_| if (it.nextCodepointSlice() == null) break;
    return text[0..it.i];
}

const Frame = struct { node: Node, app: []const u8, title: []const u8, pid: i32, active: bool };

/// Every window that AT-SPI knows, Vouy's too.
fn frames(arena: Allocator, b: *dbus.Bus, deadline: i64) desktop.Failure![]Frame {
    var apps: std.ArrayList(Node) = .empty;
    {
        const answer = b.one(try dbus.method("org.a11y.atspi.Registry", root, accessible, "GetChildren", &.{}), @max(1, deadline - sys.now()));
        defer if (answer) |m| dbus.free(m);
        try nodes(arena, answer, 80, &apps);
    }
    const calls = try arena.alloc(*dbus.Msg, apps.items.len * 3);
    const answers = try arena.alloc(?*dbus.Msg, calls.len);
    for (apps.items, 0..) |app, i| {
        calls[i * 3] = try get(app, "Name");
        calls[i * 3 + 1] = try ask(app, "GetChildren", &.{});
        calls[i * 3 + 2] = try dbus.method("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "GetConnectionUnixProcessID", &.{.{ .s = app.bus }});
    }
    b.exchange(calls, answers, deadline, quiet);
    defer dbus.release(answers);

    var out: std.ArrayList(Frame) = .empty;
    for (0..apps.items.len) |i| {
        var tops: std.ArrayList(Node) = .empty;
        try nodes(arena, answers[i * 3 + 1], 20, &tops);
        for (tops.items) |n| try out.append(arena, .{
            .node = n,
            .app = try arena.dupe(u8, textOf(answers[i * 3])),
            .title = "",
            .pid = std.math.lossyCast(i32, numberOf(answers[i * 3 + 2]) orelse 0),
            .active = false,
        });
    }
    const more = try arena.alloc(*dbus.Msg, out.items.len * 2);
    const told = try arena.alloc(?*dbus.Msg, more.len);
    for (out.items, 0..) |f, i| {
        more[i * 2] = try get(f.node, "Name");
        more[i * 2 + 1] = try ask(f.node, "GetState", &.{});
    }
    b.exchange(more, told, deadline, quiet);
    defer dbus.release(told);
    for (out.items, 0..) |*f, i| {
        f.title = try arena.dupe(u8, textOf(told[i * 2]));
        f.active = on(states(told[i * 2 + 1]), state.active);
    }
    return out.items;
}

/// The windows AT-SPI knows, for desktops that tell nobody else. They have no
/// place on the screen.
pub fn windows(arena: Allocator) desktop.Failure![]Window {
    const b = try connect();
    const list = try frames(arena, b, sys.now() + budget);
    const out = try arena.alloc(Window, list.len);
    for (list, out) |f, *w| w.* = .{ .app = f.app, .title = f.title, .pid = f.pid, .active = f.active };
    return out;
}

fn best(list: []const Frame, front: ?Window) ?Frame {
    var top: ?Frame = null;
    var most: u8 = 0;
    for (list) |f| {
        if ((Window{ .app = f.app, .pid = f.pid }).mine()) continue;
        var score: u8 = @intFromBool(f.active);
        if (front) |w| {
            if (w.title.len > 0 and std.mem.eql(u8, w.title, f.title)) score += 4;
            if (w.pid != 0 and w.pid == f.pid) score += 2;
        }
        if (score > most) {
            most = score;
            top = f;
        }
    }
    return top;
}

/// The window in front with what can be used in it.
pub fn scene(arena: Allocator, front: ?Window, limit: usize) desktop.Failure!Scene {
    var out: Scene = .{};
    if (front) |w| out = .{ .app = w.app, .title = w.title };
    const b = connect() catch return out;
    const deadline = sys.now() + budget;
    const top = best(frames(arena, b, deadline) catch return out, front) orelse return out;
    if (out.app.len == 0) out.app = top.app;
    if (out.title.len == 0) out.title = top.title;

    var found: std.ArrayList(Element) = .empty;
    var queue: std.ArrayList(Node) = .empty;
    try queue.append(arena, top.node);
    var move: struct { x: i32 = 0, y: i32 = 0 } = .{};
    var texts: usize = 0;
    var at: usize = 0;
    while (at < queue.items.len and found.items.len < limit and sys.now() < deadline) {
        const first = at == 0;
        const some = queue.items[at..@min(at + 64, queue.items.len)];
        at += some.len;
        const asked = 5;
        const calls = try arena.alloc(*dbus.Msg, some.len * asked);
        const answers = try arena.alloc(?*dbus.Msg, calls.len);
        for (some, 0..) |n, i| {
            calls[i * asked] = try ask(n, "GetRole", &.{});
            calls[i * asked + 1] = try ask(n, "GetState", &.{});
            calls[i * asked + 2] = try get(n, "Name");
            calls[i * asked + 3] = try get(n, "ChildCount");
            calls[i * asked + 4] = try dbus.method(n.bus, n.path, "org.a11y.atspi.Component", "GetExtents", &.{.{ .u = 0 }});
        }
        b.exchange(calls, answers, deadline, quiet);
        defer dbus.release(answers);

        // The second round asks only for what the first one shows is needed.
        const Seen = struct { node: Node, role: Role, set: u64, name: []const u8, box: win.Rect, kids: ?[2]usize = null, about: ?usize = null, length: ?usize = null, report: bool };
        var seen: std.ArrayList(Seen) = .empty;
        var more: std.ArrayList(*dbus.Msg) = .empty;
        for (some, 0..) |n, i| {
            const role: Role = @fromBackingInt(std.math.lossyCast(u32, numberOf(answers[i * asked]) orelse continue));
            const set = states(answers[i * asked + 1]);
            const box = extents(answers[i * asked + 4]) orelse win.Rect{};
            if (first) {
                // Some apps count from their window's corner, not the screen's.
                if (front) |w| if (@abs(box.x) <= 1 and @abs(box.y) <= 1) {
                    move = .{ .x = w.left, .y = w.top };
                };
            } else if (!on(set, state.showing)) continue; // Nor is anything in it.
            var s: Seen = .{ .node = n, .role = role, .set = set, .box = box, .name = textOf(answers[i * asked + 2]), .report = role.word() != null and box.w > 3 and box.h > 3 };
            const count = numberOf(answers[i * asked + 3]) orelse 0;
            // Nothing below a password field is read.
            if (count > 0 and role != .password_text) {
                const from = more.items.len;
                if (count <= 200) {
                    try more.append(arena, try ask(n, "GetChildren", &.{}));
                } else for (0..80) |k| try more.append(arena, try ask(n, "GetChildAtIndex", &.{.{ .i = @intCast(k) }}));
                s.kids = .{ from, more.items.len };
            }
            if (s.report and s.name.len == 0) {
                s.about = more.items.len;
                try more.append(arena, try get(n, "Description"));
            }
            if (s.report and role.field()) {
                s.length = more.items.len;
                try more.append(arena, try dbus.property(n.bus, n.path, "org.a11y.atspi.Text", "CharacterCount"));
            }
            try seen.append(arena, s);
        }
        const told = try arena.alloc(?*dbus.Msg, more.items.len);
        b.exchange(more.items, told, deadline, quiet);
        defer dbus.release(told);

        var reads: std.ArrayList(*dbus.Msg) = .empty;
        var values: std.ArrayList(?usize) = .empty;
        for (seen.items) |s| {
            const n = if (s.length) |l| numberOf(told[l]) orelse 0 else 0;
            try values.append(arena, if (n > 0) reads.items.len else null);
            if (n > 0) try reads.append(arena, try dbus.method(s.node.bus, s.node.path, "org.a11y.atspi.Text", "GetText", &.{ .{ .i = 0 }, .{ .i = std.math.lossyCast(i32, @min(90, n)) } }));
        }
        const words = try arena.alloc(?*dbus.Msg, reads.items.len);
        b.exchange(reads.items, words, deadline, quiet);
        defer dbus.release(words);

        for (seen.items, values.items) |s, v| {
            if (s.kids) |k| for (told[k[0]..k[1]]) |answer| {
                if (queue.items.len < most_nodes) try nodes(arena, answer, 80, &queue);
            };
            if (!s.report or found.items.len >= limit) continue;
            var name = s.name;
            if (s.about) |i| name = textOf(told[i]);
            if (name.len == 0 and !s.role.field() and s.role != .password_text) continue;
            if (s.role.plain()) {
                texts += 1;
                if (texts > 45) continue;
            }
            const value = if (v) |i| textOf(words[i]) else "";
            const cx = s.box.x +| @divTrunc(s.box.w, 2) +| move.x;
            const cy = s.box.y +| @divTrunc(s.box.h, 2) +| move.y;
            try found.append(arena, .{
                .role = s.role.word().?,
                .name = try arena.dupe(u8, clip(name, 90)),
                .value = if (hidden(value)) "" else try arena.dupe(u8, clip(value, 90)),
                .focused = on(s.set, state.focused),
                .cx = cx,
                .cy = cy,
                .handle = remember(s.node, s.role, cx, cy),
            });
        }
    }
    out.elements = found.items;
    return out;
}

/// Dots that stand for a password, in an app that does not call it one.
fn hidden(value: []const u8) bool {
    var it = (std.unicode.Utf8View.init(value) catch return true).iterator();
    var n: usize = 0;
    while (it.nextCodepoint()) |c| : (n += 1) switch (c) {
        '*', '•', '●', '∙', '⚫', '⬤' => {},
        else => return false,
    };
    return n > 0;
}

fn remember(n: Node, role: Role, cx: i32, cy: i32) u64 {
    const to = &held[next_handle % held.len];
    to.* = .{};
    if (n.bus.len > to.bus.len or n.path.len > to.path.len) return 0;
    to.handle = next_handle;
    to.role = role;
    to.cx = cx;
    to.cy = cy;
    @memcpy(to.bus[0..n.bus.len], n.bus);
    @memcpy(to.path[0..n.path.len], n.path);
    next_handle += 1;
    return to.handle;
}

fn recall(handle: u64) ?*Held {
    const h = &held[handle % held.len];
    return if (handle != 0 and h.handle == handle) h else null;
}

/// Where a control was when it was read.
pub fn placeOf(handle: u64) ?[2]i32 {
    const h = recall(handle) orelse return null;
    return .{ h.cx, h.cy };
}

/// Which of a control's actions is a click. Null when none is for certain:
/// `activate` in a text field sends it, and in a list it may open the item.
fn clickAction(names: []const []const u8, role: Role) ?usize {
    for (names, 0..) |n, i| {
        for ([_][]const u8{ "click", "press", "toggle", "jump", "check", "uncheck", "select" }) |ok| if (std.ascii.eqlIgnoreCase(n, ok)) return i;
    }
    switch (role) {
        .push_button, .toggle_button, .link, .menu_item, .page_tab, .check_box, .radio_button => {},
        else => return null,
    }
    for (names, 0..) |n, i| if (std.ascii.eqlIgnoreCase(n, "activate")) return i;
    return null;
}

/// Presses a control without the mouse. False when that did not work, so the
/// mouse has to.
pub fn press(handle: u64) bool {
    const h = recall(handle) orelse return false;
    const b = connect() catch return false;
    if (h.role.field() or h.role == .password_text) {
        const m = dbus.method(&h.bus, &h.path, "org.a11y.atspi.Component", "GrabFocus", &.{}) catch return false;
        const answer = b.one(m, 500);
        defer if (answer) |a| dbus.free(a);
        return (numberOf(answer) orelse 0) != 0;
    }
    var calls: [4]*dbus.Msg = undefined;
    for (&calls, 0..) |*m, i| m.* = dbus.method(&h.bus, &h.path, "org.a11y.atspi.Action", "GetName", &.{.{ .i = @intCast(i) }}) catch {
        for (calls[0..i]) |made| dbus.free(made);
        return false;
    };
    var answers: [4]?*dbus.Msg = undefined;
    b.exchange(&calls, &answers, sys.now() + 300, 300);
    defer dbus.release(&answers);
    var names: [4][]const u8 = undefined;
    for (&names, answers) |*n, a| n.* = textOf(a);
    const index = clickAction(&names, h.role) orelse return false;
    const answer = b.one(dbus.method(&h.bus, &h.path, "org.a11y.atspi.Action", "DoAction", &.{.{ .i = @intCast(index) }}) catch return false, 700);
    defer if (answer) |a| dbus.free(a);
    // An app that opens a dialog answers only after it closes. A second click
    // would then be one too many.
    if (answer == null) return true;
    return !dbus.failed(answer) and (numberOf(answer) orelse 0) != 0;
}

pub const Insert = enum { done, secret, no };

/// Puts text into the field with the keyboard, for text no key can write.
pub fn insert(arena: Allocator, front: ?Window, text: []const u8) Insert {
    const now = scene(arena, front, 200) catch return .no;
    const handle = for (now.elements) |e| {
        if (e.focused) break e.handle;
    } else return .no;
    const h = recall(handle) orelse return .no;
    if (h.role == .password_text) return .secret;
    if (!h.role.field()) return .no;
    const b = connect() catch return .no;
    const iface = "org.a11y.atspi.Text";
    var answers: [3]?*dbus.Msg = undefined;
    b.exchange(&.{
        dbus.property(&h.bus, &h.path, iface, "CharacterCount") catch return .no,
        dbus.property(&h.bus, &h.path, iface, "CaretOffset") catch return .no,
        dbus.method(&h.bus, &h.path, iface, "GetNSelections", &.{}) catch return .no,
    }, &answers, sys.now() + 300, 300);
    defer dbus.release(&answers);
    const before = numberOf(answers[0]) orelse return .no;
    const caret = numberOf(answers[1]) orelse return .no;
    // Typing replaces a selection, inserting would not.
    if (caret < 0 or (numberOf(answers[2]) orelse 1) > 0) return .no;
    const z = arena.dupeSentinel(u8, text, 0) catch return .no;
    // libdbus ends the process on broken text.
    if (std.mem.findScalar(u8, text, 0) != null or !std.unicode.utf8ValidateSlice(text)) return .no;
    const did = b.one(dbus.method(&h.bus, &h.path, "org.a11y.atspi.EditableText", "InsertText", &.{ .{ .i = std.math.lossyCast(i32, caret) }, .{ .s = z }, .{ .i = @intCast(text.len) } }) catch return .no, 700);
    defer if (did) |a| dbus.free(a);
    if (did != null and (dbus.failed(did) or (numberOf(did) orelse 0) == 0)) return .no;
    // Some apps say yes and do nothing.
    const after = b.one(dbus.property(&h.bus, &h.path, iface, "CharacterCount") catch return .done, 300);
    defer if (after) |a| dbus.free(a);
    return if ((numberOf(after) orelse before + 1) > before) .done else .no;
}

const t = std.testing;

test "only a certain click counts as one" {
    try t.expectEqual(1, clickAction(&.{ "menu", "Click" }, .push_button).?);
    try t.expectEqual(0, clickAction(&.{"activate"}, .link).?);
    try t.expectEqual(null, clickAction(&.{"activate"}, .entry));
    try t.expectEqual(null, clickAction(&.{ "expand or contract", "edit", "activate" }, .table_cell));
    try t.expectEqual(null, clickAction(&.{ "", "", "", "" }, .push_button));
}

test "password dots are not a value" {
    try t.expect(hidden("•••"));
    try t.expect(hidden("****"));
    try t.expect(!hidden("a*"));
    try t.expect(!hidden(""));
}

test "text is cut between characters" {
    try t.expectEqualStrings("سل", clip("سلام", 2));
    try t.expectEqualStrings("ab", clip("ab", 9));
}

test "a handle lasts until its place is needed" {
    const n: Node = .{ .bus = ":1.7", .path = "/org/a11y/atspi/accessible/9" };
    const a = remember(n, .link, 3, 4);
    try t.expectEqual([2]i32{ 3, 4 }, placeOf(a).?);
    for (0..held.len) |_| _ = remember(n, .link, 0, 0);
    try t.expectEqual(null, placeOf(a));
    try t.expectEqual(null, placeOf(0));
}

test "the frame with the window's title is read, never Vouy's" {
    const n: Node = .{ .bus = "", .path = "" };
    const list = [_]Frame{
        .{ .node = n, .app = "vouy", .title = "A", .pid = 1, .active = true },
        .{ .node = n, .app = "gedit", .title = "B", .pid = 2, .active = true },
        .{ .node = n, .app = "firefox", .title = "A", .pid = 3, .active = false },
    };
    try t.expectEqualStrings("firefox", best(&list, .{ .title = "A" }).?.app);
    try t.expectEqualStrings("gedit", best(&list, null).?.app);
    try t.expectEqual(null, best(list[0..1], .{ .title = "A" }));
}
