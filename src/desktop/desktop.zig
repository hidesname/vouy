//! Computer control for Glide, in the app's own process: reads the window in
//! front, moves the mouse, types and presses keys. One request in, one answer
//! out, both JSON. The caller sends one request at a time (`app/src/computer.rs`
//! holds the lock), so a driver may keep state without locking.

const std = @import("std");
const builtin = @import("builtin");

const driver = switch (builtin.os.tag) {
    .windows => @import("windows.zig"),
    .linux => @import("linux.zig"),
    .macos => @import("macos.zig"),
    else => @import("unsupported.zig"),
};

/// Places are screen pixels (points on macOS), from the top left.
pub const Request = struct {
    action: []const u8,
    x: ?f64 = null,
    y: ?f64 = null,
    to_x: ?f64 = null,
    to_y: ?f64 = null,
    dx: f64 = 0,
    dy: f64 = 0,
    text: []const u8 = "",
    combo: []const u8 = "",
    app: []const u8 = "",
    title: []const u8 = "",
    url: []const u8 = "",
    window_op: []const u8 = "focus",
    /// A control from the last scenes. Pressing it leaves the mouse alone.
    handle: ?u64 = null,
    max_items: usize = 220,
};

pub const Answer = std.json.Stringify;

/// What a driver may fail with. Each has one sentence for the person.
pub const Failure = error{ NotAllowed, Unsupported, NotFound, BadRequest, Refused, OutOfMemory, WriteFailed };

fn sentence(e: Failure) []const u8 {
    return switch (e) {
        error.NotAllowed => "not allowed",
        error.Unsupported => "this system does not support that",
        error.NotFound => "not found",
        error.BadRequest => "that request is not complete",
        error.Refused => "the system did not accept the input",
        error.OutOfMemory => "out of memory",
        error.WriteFailed => "the answer is too long",
    };
}

/// Answers one request. Returns the length written to `out`, or 0 when not
/// even an error fits.
export fn vouy_desktop_call(req: [*]const u8, req_len: usize, out: [*]u8, out_cap: usize) usize {
    return answer(req[0..req_len], out[0..out_cap]);
}

fn answer(req: []const u8, out: []u8) usize {
    var arena_state = std.heap.ArenaAllocator.init(if (builtin.is_test) std.testing.allocator else std.heap.c_allocator);
    defer arena_state.deinit();
    const arena = arena_state.allocator();
    const parsed = std.json.parseFromSliceLeaky(Request, arena, req, .{ .ignore_unknown_fields = true }) catch return fail(out, error.BadRequest);
    var writer = std.Io.Writer.fixed(out);
    var json: Answer = .{ .writer = &writer };
    run(arena, parsed, &json) catch |e| return fail(out, e);
    return writer.end;
}

/// A driver writes the fields of its answer. `ok` is already there.
fn run(arena: std.mem.Allocator, req: Request, json: *Answer) Failure!void {
    try json.beginObject();
    try json.objectField("ok");
    try json.write(true);
    try driver.call(arena, req, json);
    try json.endObject();
}

fn fail(out: []u8, e: Failure) usize {
    var writer = std.Io.Writer.fixed(out);
    std.json.Stringify.value(.{ .ok = false, .code = @errorName(e), .@"error" = sentence(e) }, .{}, &writer) catch return 0;
    return writer.end;
}

pub const Mods = packed struct { ctrl: bool = false, shift: bool = false, alt: bool = false, super: bool = false };

pub const Named = enum { enter, tab, space, backspace, delete, escape, home, end, page_up, page_down, left, right, up, down, f1, f2, f3, f4, f5, f6, f7, f8, f9, f10, f11, f12 };

pub const Key = union(enum) {
    named: Named,
    /// A character. The driver finds its key on the layout the person uses.
    char: u21,
};

pub const Combo = struct { mods: Mods = .{}, key: Key };

const names = std.StaticStringMap(Named).initComptime(.{
    .{ "return", .enter },        .{ "enter", .enter },        .{ "tab", .tab },    .{ "space", .space },
    .{ "backspace", .backspace }, .{ "delete", .delete },      .{ "del", .delete }, .{ "forwarddelete", .delete },
    .{ "escape", .escape },       .{ "esc", .escape },         .{ "home", .home },  .{ "end", .end },
    .{ "pageup", .page_up },      .{ "pagedown", .page_down }, .{ "left", .left },  .{ "right", .right },
    .{ "up", .up },               .{ "down", .down },          .{ "f1", .f1 },      .{ "f2", .f2 },
    .{ "f3", .f3 },               .{ "f4", .f4 },              .{ "f5", .f5 },      .{ "f6", .f6 },
    .{ "f7", .f7 },               .{ "f8", .f8 },              .{ "f9", .f9 },      .{ "f10", .f10 },
    .{ "f11", .f11 },             .{ "f12", .f12 },
});

const words = std.StaticStringMap(u21).initComptime(.{
    .{ "plus", '+' }, .{ "minus", '-' }, .{ "equal", '=' }, .{ "comma", ',' }, .{ "period", '.' }, .{ "slash", '/' },
});

/// Reads `ctrl+shift+t`, `cmd++` or `return`. Null for what is not a key.
pub fn parseCombo(text: []const u8) ?Combo {
    var buf: [48]u8 = undefined;
    const trimmed = std.mem.trim(u8, text, " ");
    if (trimmed.len == 0 or trimmed.len > buf.len) return null;
    var rest: []const u8 = std.ascii.lowerString(&buf, trimmed);
    var mods: Mods = .{};
    while (std.mem.indexOfScalar(u8, rest[1..], '+')) |i| {
        const mod = std.mem.trim(u8, rest[0 .. i + 1], " ");
        if (eql(mod, &.{ "ctrl", "control" })) {
            mods.ctrl = true;
        } else if (eql(mod, &.{"shift"})) {
            mods.shift = true;
        } else if (eql(mod, &.{ "alt", "option", "opt" })) {
            mods.alt = true;
        } else if (eql(mod, &.{ "cmd", "command", "super", "win", "meta" })) {
            mods.super = true;
        } else return null;
        rest = std.mem.trimStart(u8, rest[i + 2 ..], " ");
        if (rest.len == 0) return null;
    }
    if (names.get(rest)) |n| {
        // On a Mac the key called Delete goes back.
        const key: Named = if (n == .delete and builtin.os.tag == .macos and !std.mem.startsWith(u8, rest, "forward")) .backspace else n;
        return .{ .mods = mods, .key = .{ .named = key } };
    }
    if (words.get(rest)) |c| return .{ .mods = mods, .key = .{ .char = c } };
    const len = std.unicode.utf8ByteSequenceLength(rest[0]) catch return null;
    if (len != rest.len) return null;
    return .{ .mods = mods, .key = .{ .char = std.unicode.utf8Decode(rest) catch return null } };
}

fn eql(text: []const u8, any: []const []const u8) bool {
    for (any) |a| if (std.mem.eql(u8, text, a)) return true;
    return false;
}

/// Only web pages. Everything else could start a program.
pub fn webAddress(url: []const u8) bool {
    const web = std.ascii.startsWithIgnoreCase(url, "https://") or std.ascii.startsWithIgnoreCase(url, "http://");
    for (url) |c| if (c <= ' ' or c == 0x7f or c == '"') return false;
    return web;
}

test "key names are read with their modifiers" {
    const t = std.testing;
    try t.expectEqual(Combo{ .mods = .{ .ctrl = true, .shift = true }, .key = .{ .char = 't' } }, parseCombo("Ctrl+Shift+T").?);
    try t.expectEqual(Combo{ .mods = .{ .super = true }, .key = .{ .char = '+' } }, parseCombo("cmd++").?);
    try t.expectEqual(Combo{ .key = .{ .char = '+' } }, parseCombo("+").?);
    try t.expectEqual(Combo{ .key = .{ .named = .enter } }, parseCombo("return").?);
    try t.expectEqual(Combo{ .mods = .{ .super = true }, .key = .{ .char = 'é' } }, parseCombo("cmd+é").?);
    for ([_][]const u8{ "", "ctrl+", "nope", "hyper+a", "ab" }) |bad| try t.expect(parseCombo(bad) == null);
}

test "only web pages open" {
    try std.testing.expect(webAddress("https://a.b/?q=1&r=2%26#x"));
    for ([_][]const u8{ "file:///etc/passwd", "javascript:alert(1)", "https://a b", "calc.exe", "https://a\"b" }) |bad| try std.testing.expect(!webAddress(bad));
}

test "a bad request is answered, not crashed on" {
    var out: [256]u8 = undefined;
    for ([_][]const u8{ "", "{", "[]", "{\"action\":\"no such thing\"}" }) |bad| {
        const n = answer(bad, &out);
        try std.testing.expect(std.mem.startsWith(u8, out[0..n], "{\"ok\":false"));
    }
}
