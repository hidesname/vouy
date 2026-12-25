//! D-Bus through libdbus, opened at run time. Calls go out together and their
//! answers are collected as they come, so a hundred cost about as much as one.

const std = @import("std");
const sys = @import("linux_sys.zig");

pub const Msg = opaque {};
pub const Conn = opaque {};
/// libdbus keeps its own state in here. It is 72 bytes today.
pub const Iter = extern struct {
    space: [16]u64 = @splat(0),

    pub fn kind(it: *Iter) u8 {
        return @intCast(lib.?.dbus_message_iter_get_arg_type(it) & 0xff);
    }

    pub fn next(it: *Iter) bool {
        return lib.?.dbus_message_iter_next(it) != 0;
    }

    /// What is inside an array, a struct, an entry or a variant.
    pub fn inside(it: *Iter) Iter {
        var sub: Iter = .{};
        switch (it.kind()) {
            'a', 'r', 'e', 'v' => lib.?.dbus_message_iter_recurse(it, &sub),
            else => _ = lib.?.dbus_message_iter_init(empty() orelse return sub, &sub),
        }
        return sub;
    }

    /// Text or a path. It lives as long as the message.
    pub fn text(it: *Iter) []const u8 {
        switch (it.kind()) {
            's', 'o' => {
                var p: [*:0]const u8 = "";
                lib.?.dbus_message_iter_get_basic(it, @ptrCast(&p));
                return std.mem.span(p);
            },
            'v' => {
                var sub = it.inside();
                return if (sub.kind() == 'v') "" else sub.text();
            },
            else => return "",
        }
    }

    /// Any number, cut to what fits. Other programs may send anything.
    pub fn int(it: *Iter, comptime T: type) ?T {
        return std.math.lossyCast(T, it.number() orelse return null);
    }

    pub fn number(it: *Iter) ?f64 {
        var raw: u64 align(8) = 0;
        const k = it.kind();
        switch (k) {
            'v' => {
                var sub = it.inside();
                return if (sub.kind() == 'v') null else sub.number();
            },
            'i', 'u', 'd', 'b', 'x', 't' => lib.?.dbus_message_iter_get_basic(it, @ptrCast(&raw)),
            else => return null,
        }
        const low: *const [8]u8 = @ptrCast(&raw);
        return switch (k) {
            'i' => @floatFromInt(std.mem.bytesToValue(i32, low[0..4])),
            'u', 'b' => @floatFromInt(std.mem.bytesToValue(u32, low[0..4])),
            'x' => @floatFromInt(@as(i64, @bitCast(raw))),
            't' => @floatFromInt(raw),
            else => @bitCast(raw),
        };
    }

    /// The value for a key of an `a{sv}`.
    pub fn get(it: *Iter, key: []const u8) ?Iter {
        if (it.kind() != 'a') return null;
        var list = it.inside();
        while (list.kind() == 'e') {
            var entry = list.inside();
            if (std.mem.eql(u8, entry.text(), key)) {
                if (!entry.next() or entry.kind() != 'v') return null;
                return entry.inside();
            }
            if (!list.next()) break;
        }
        return null;
    }
};

var none: ?*Msg = null;
fn empty() ?*Msg {
    if (none == null) none = lib.?.dbus_message_new(2);
    return none;
}

const Lib = struct {
    dbus_threads_init_default: *const fn () callconv(.c) u32,
    dbus_bus_get_private: *const fn (c_int, ?*anyopaque) callconv(.c) ?*Conn,
    dbus_connection_open_private: *const fn ([*:0]const u8, ?*anyopaque) callconv(.c) ?*Conn,
    dbus_bus_register: *const fn (*Conn, ?*anyopaque) callconv(.c) u32,
    dbus_bus_get_unique_name: *const fn (*Conn) callconv(.c) ?[*:0]const u8,
    dbus_bus_add_match: *const fn (*Conn, [*:0]const u8, ?*anyopaque) callconv(.c) void,
    dbus_connection_set_exit_on_disconnect: *const fn (*Conn, u32) callconv(.c) void,
    dbus_connection_get_is_connected: *const fn (*Conn) callconv(.c) u32,
    dbus_connection_send: *const fn (*Conn, *Msg, ?*u32) callconv(.c) u32,
    dbus_connection_read_write: *const fn (*Conn, c_int) callconv(.c) u32,
    dbus_connection_pop_message: *const fn (*Conn) callconv(.c) ?*Msg,
    dbus_connection_close: *const fn (*Conn) callconv(.c) void,
    dbus_connection_unref: *const fn (*Conn) callconv(.c) void,
    dbus_message_new: *const fn (c_int) callconv(.c) ?*Msg,
    dbus_message_new_method_call: *const fn (?[*:0]const u8, [*:0]const u8, ?[*:0]const u8, [*:0]const u8) callconv(.c) ?*Msg,
    dbus_message_unref: *const fn (*Msg) callconv(.c) void,
    dbus_message_get_type: *const fn (*Msg) callconv(.c) c_int,
    dbus_message_get_reply_serial: *const fn (*Msg) callconv(.c) u32,
    dbus_message_get_member: *const fn (*Msg) callconv(.c) ?[*:0]const u8,
    dbus_message_get_path: *const fn (*Msg) callconv(.c) ?[*:0]const u8,
    dbus_message_get_sender: *const fn (*Msg) callconv(.c) ?[*:0]const u8,
    dbus_message_iter_init: *const fn (*Msg, *Iter) callconv(.c) u32,
    dbus_message_iter_init_append: *const fn (*Msg, *Iter) callconv(.c) void,
    dbus_message_iter_append_basic: *const fn (*Iter, c_int, *const anyopaque) callconv(.c) u32,
    dbus_message_iter_open_container: *const fn (*Iter, c_int, ?[*:0]const u8, *Iter) callconv(.c) u32,
    dbus_message_iter_close_container: *const fn (*Iter, *Iter) callconv(.c) u32,
    dbus_message_iter_get_arg_type: *const fn (*Iter) callconv(.c) c_int,
    dbus_message_iter_next: *const fn (*Iter) callconv(.c) u32,
    dbus_message_iter_recurse: *const fn (*Iter, *Iter) callconv(.c) void,
    dbus_message_iter_get_basic: *const fn (*Iter, *anyopaque) callconv(.c) void,
};

var lib: ?Lib = null;
var tried = false;

pub fn ready() bool {
    if (!tried) {
        tried = true;
        lib = sys.load(Lib, &.{ "libdbus-1.so.3", "libdbus-1.so" });
        if (lib) |l| _ = l.dbus_threads_init_default();
    }
    return lib != null;
}

pub const Arg = union(enum) {
    s: [:0]const u8,
    /// A path. libdbus ends the process on a malformed one, so only paths
    /// that came from the bus or are written here belong in it.
    o: [:0]const u8,
    u: u32,
    i: i32,
    d: f64,
    b: bool,
    /// An `a{sv}`.
    options: []const Option,
};
pub const Option = struct { []const u8, Arg };

fn append(it: *Iter, arg: Arg) error{OutOfMemory}!void {
    const l = lib.?;
    const done = switch (arg) {
        .s => |v| l.dbus_message_iter_append_basic(it, 's', @ptrCast(&v.ptr)),
        .o => |v| l.dbus_message_iter_append_basic(it, 'o', @ptrCast(&v.ptr)),
        .u => |v| l.dbus_message_iter_append_basic(it, 'u', &v),
        .i => |v| l.dbus_message_iter_append_basic(it, 'i', &v),
        .d => |v| l.dbus_message_iter_append_basic(it, 'd', &v),
        .b => |v| l.dbus_message_iter_append_basic(it, 'b', &@as(u32, @intFromBool(v))),
        .options => |list| {
            var array: Iter = .{};
            if (l.dbus_message_iter_open_container(it, 'a', "{sv}", &array) == 0) return error.OutOfMemory;
            for (list) |o| {
                var entry: Iter = .{};
                var value: Iter = .{};
                var key: [64:0]u8 = @splat(0);
                @memcpy(key[0..o[0].len], o[0]);
                if (l.dbus_message_iter_open_container(&array, 'e', null, &entry) == 0) return error.OutOfMemory;
                try append(&entry, .{ .s = key[0..o[0].len :0] });
                const signature: [1:0]u8 = .{@tagName(o[1])[0]};
                if (l.dbus_message_iter_open_container(&entry, 'v', &signature, &value) == 0) return error.OutOfMemory;
                try append(&value, o[1]);
                _ = l.dbus_message_iter_close_container(&entry, &value);
                _ = l.dbus_message_iter_close_container(&array, &entry);
            }
            _ = l.dbus_message_iter_close_container(it, &array);
            return;
        },
    };
    if (done == 0) return error.OutOfMemory;
}

pub fn method(to: [*:0]const u8, object: [*:0]const u8, interface: [*:0]const u8, name: [*:0]const u8, args: []const Arg) error{OutOfMemory}!*Msg {
    const m = lib.?.dbus_message_new_method_call(to, object, interface, name) orelse return error.OutOfMemory;
    errdefer free(m);
    var it: Iter = .{};
    lib.?.dbus_message_iter_init_append(m, &it);
    for (args) |a| try append(&it, a);
    return m;
}

pub fn property(to: [*:0]const u8, object: [*:0]const u8, interface: [:0]const u8, name: [:0]const u8) error{OutOfMemory}!*Msg {
    return method(to, object, "org.freedesktop.DBus.Properties", "Get", &.{ .{ .s = interface }, .{ .s = name } });
}

pub fn free(m: *Msg) void {
    lib.?.dbus_message_unref(m);
}

/// The arguments of an answer, or null when the call failed or never came back.
pub fn read(m: ?*Msg) ?Iter {
    const msg = m orelse return null;
    if (lib.?.dbus_message_get_type(msg) == 3) return null;
    var it: Iter = .{};
    _ = lib.?.dbus_message_iter_init(msg, &it);
    return it;
}

/// The other side said no, as opposed to saying nothing.
pub fn failed(m: ?*Msg) bool {
    return lib.?.dbus_message_get_type(m orelse return false) == 3;
}

pub fn pathOf(m: *Msg) []const u8 {
    return std.mem.span(lib.?.dbus_message_get_path(m) orelse return "");
}

pub fn member(m: *Msg) []const u8 {
    return std.mem.span(lib.?.dbus_message_get_member(m) orelse return "");
}

pub fn sender(m: *Msg) []const u8 {
    return std.mem.span(lib.?.dbus_message_get_sender(m) orelse return "");
}

/// One connection of our own. Nothing else in the app reads from it.
pub const Bus = struct {
    conn: *Conn,
    /// Signals and calls that came while something else was awaited.
    kept: [8]?*Msg = @splat(null),

    pub fn session() ?Bus {
        if (!ready()) return null;
        const conn = lib.?.dbus_bus_get_private(0, null) orelse return null;
        lib.?.dbus_connection_set_exit_on_disconnect(conn, 0);
        return .{ .conn = conn };
    }

    pub fn at(address: [*:0]const u8) ?Bus {
        if (!ready()) return null;
        const conn = lib.?.dbus_connection_open_private(address, null) orelse return null;
        lib.?.dbus_connection_set_exit_on_disconnect(conn, 0);
        var bus: Bus = .{ .conn = conn };
        if (lib.?.dbus_bus_register(conn, null) == 0) {
            bus.close();
            return null;
        }
        // Registering may turn this back on.
        lib.?.dbus_connection_set_exit_on_disconnect(conn, 0);
        return bus;
    }

    pub fn alive(b: *Bus) bool {
        return lib.?.dbus_connection_get_is_connected(b.conn) != 0;
    }

    pub fn close(b: *Bus) void {
        b.forget();
        lib.?.dbus_connection_close(b.conn);
        lib.?.dbus_connection_unref(b.conn);
    }

    pub fn forget(b: *Bus) void {
        for (&b.kept) |*k| if (k.*) |m| {
            free(m);
            k.* = null;
        };
    }

    pub fn name(b: *Bus) [:0]const u8 {
        return std.mem.span(lib.?.dbus_bus_get_unique_name(b.conn) orelse return "");
    }

    pub fn match(b: *Bus, rule: [*:0]const u8) void {
        lib.?.dbus_bus_add_match(b.conn, rule, null);
    }

    /// Sends all calls and waits for their answers, until `deadline` or until
    /// nothing came for `quiet` milliseconds. Takes the calls. The answers
    /// belong to the caller: see `release`.
    pub fn exchange(b: *Bus, calls: []const *Msg, answers: []?*Msg, deadline: i64, quiet: i64) void {
        @memset(answers, null);
        const serials = std.heap.c_allocator.alloc(u32, calls.len) catch {
            for (calls) |m| free(m);
            return;
        };
        defer std.heap.c_allocator.free(serials);
        for (calls, serials) |m, *s| {
            s.* = 0;
            _ = lib.?.dbus_connection_send(b.conn, m, s);
            free(m);
        }
        var left = calls.len;
        var last = sys.now();
        while (left > 0) {
            while (lib.?.dbus_connection_pop_message(b.conn)) |m| {
                if (place(serials, lib.?.dbus_message_get_reply_serial(m))) |i| {
                    if (answers[i] == null) {
                        answers[i] = m;
                        left -= 1;
                        last = sys.now();
                        continue;
                    }
                }
                b.keep(m);
            }
            if (left == 0) return;
            const wait = @min(deadline, last + quiet) - sys.now();
            if (wait <= 0) return;
            if (lib.?.dbus_connection_read_write(b.conn, @intCast(wait)) == 0) return;
        }
    }

    pub fn one(b: *Bus, m: *Msg, ms: i64) ?*Msg {
        var answer: [1]?*Msg = undefined;
        b.exchange(&.{m}, &answer, sys.now() + ms, ms);
        return answer[0];
    }

    /// Keeps signals and calls to us. Late answers go.
    fn keep(b: *Bus, m: *Msg) void {
        const kind = lib.?.dbus_message_get_type(m);
        if ((kind == 1 or kind == 4) and !std.mem.startsWith(u8, member(m), "Name")) {
            for (&b.kept) |*k| if (k.* == null) {
                k.* = m;
                return;
            };
        }
        free(m);
    }

    /// Waits for a signal or a call with this name on one of these paths.
    pub fn await(b: *Bus, what: []const u8, paths: []const []const u8, ms: i64) ?*Msg {
        const deadline = sys.now() + ms;
        while (true) {
            while (lib.?.dbus_connection_pop_message(b.conn)) |m| b.keep(m);
            for (&b.kept) |*k| if (k.*) |m| {
                if (!std.mem.eql(u8, member(m), what)) continue;
                for (paths) |p| if (std.mem.eql(u8, pathOf(m), p)) {
                    k.* = null;
                    return m;
                };
            };
            const wait = deadline - sys.now();
            if (wait <= 0) return null;
            if (lib.?.dbus_connection_read_write(b.conn, @intCast(wait)) == 0) return null;
        }
    }
};

pub fn release(answers: []?*Msg) void {
    for (answers) |*a| if (a.*) |m| {
        free(m);
        a.* = null;
    };
}

/// Serials only grow, so the answer's place is found by halving.
fn place(serials: []const u32, serial: u32) ?usize {
    if (serial == 0) return null;
    var low: usize = 0;
    var high = serials.len;
    while (low < high) {
        const mid = low + (high - low) / 2;
        if (serials[mid] == serial) return mid;
        if (serials[mid] < serial) low = mid + 1 else high = mid;
    }
    return null;
}

test "answers find their call" {
    const s = [_]u32{ 7, 8, 9, 12 };
    try std.testing.expectEqual(0, place(&s, 7).?);
    try std.testing.expectEqual(3, place(&s, 12).?);
    try std.testing.expectEqual(null, place(&s, 10));
    try std.testing.expectEqual(null, place(&s, 0));
}
