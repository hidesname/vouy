//! The parts of the Windows driver that ask nothing of Windows: which keys and
//! mouse events a request becomes, and how names are cut. Tested on any system.

const std = @import("std");
const desktop = @import("desktop.zig");

pub const Key = extern struct { vk: u16, scan: u16 = 0, flags: u32 = 0, time: u32 = 0, extra: usize = 0 };
pub const Mouse = extern struct { dx: i32 = 0, dy: i32 = 0, data: u32 = 0, flags: u32, time: u32 = 0, extra: usize = 0 };
/// `INPUT` from winuser.h.
pub const Input = extern struct { kind: u32, data: extern union { mouse: Mouse, key: Key } };

comptime {
    if (@sizeOf(usize) == 8) {
        std.debug.assert(@sizeOf(Input) == 40);
        std.debug.assert(@offsetOf(Input, "data") == 8);
    }
}

const kind_mouse = 0;
const kind_key = 1;

const extended = 0x1;
const key_up = 0x2;
const unicode = 0x4;

const moved = 0x1;
const absolute = 0x8000;
const whole_desktop = 0x4000;
const wheel_up = 0x800;
const wheel_right = 0x1000;

pub const vk_shift = 0x10;
pub const vk_ctrl = 0x11;
pub const vk_alt = 0x12;
const vk_tab = 0x09;
const vk_enter = 0x0D;

pub fn press(vk: u16, let_go: bool) Input {
    const far = switch (vk) {
        // Without this mark these are the number pad, which Shift turns around.
        0x21...0x28, 0x2D, 0x2E, 0x5B, 0x5C, 0xA3, 0xA5 => true,
        else => false,
    };
    return .{ .kind = kind_key, .data = .{ .key = .{
        .vk = vk,
        .flags = (if (far) @as(u32, extended) else 0) | (if (let_go) @as(u32, key_up) else 0),
    } } };
}

fn letter(unit: u16, let_go: bool) Input {
    return .{ .kind = kind_key, .data = .{ .key = .{ .vk = 0, .scan = unit, .flags = unicode | (if (let_go) @as(u32, key_up) else 0) } } };
}

/// Turns text into key presses, a part at a time, because a program that gets
/// thousands at once drops some.
pub const Typing = struct {
    text: std.unicode.Utf8Iterator,
    after_cr: bool = false,

    pub const part = 80;

    pub fn init(text: []const u8) ?Typing {
        const view = std.unicode.Utf8View.init(text) catch return null;
        return .{ .text = view.iterator() };
    }

    /// The next presses, or null at the end. Never splits a character.
    pub fn next(self: *Typing, out: *[part]Input) ?[]Input {
        var n: usize = 0;
        while (n + 4 <= part) {
            const c = self.text.nextCodepoint() orelse break;
            const pair = c == '\n' and self.after_cr;
            self.after_cr = c == '\r';
            if (pair) continue;
            const vk: u16 = switch (c) {
                '\n', '\r' => vk_enter,
                '\t' => vk_tab,
                // Other control characters would be commands, not text.
                0...8, 0x0B, 0x0C, 0x0E...0x1F, 0x7F => continue,
                else => 0,
            };
            if (vk != 0) {
                out[n] = press(vk, false);
                out[n + 1] = press(vk, true);
                n += 2;
                continue;
            }
            var units: [2]u16 = undefined;
            for (units[0..encode(c, &units)]) |u| {
                out[n] = letter(u, false);
                out[n + 1] = letter(u, true);
                n += 2;
            }
        }
        return if (n == 0) null else out[0..n];
    }
};

fn encode(c: u21, out: *[2]u16) usize {
    if (c < 0x10000) {
        out[0] = @intCast(c);
        return 1;
    }
    const high = c - 0x10000;
    out[0] = @intCast(0xD800 + (high >> 10));
    out[1] = @intCast(0xDC00 + (high & 0x3FF));
    return 2;
}

fn namedKey(name: desktop.Named) u16 {
    return switch (name) {
        .enter => vk_enter,
        .tab => vk_tab,
        .space => 0x20,
        .backspace => 0x08,
        .delete => 0x2E,
        .escape => 0x1B,
        .home => 0x24,
        .end => 0x23,
        .page_up => 0x21,
        .page_down => 0x22,
        .left => 0x25,
        .up => 0x26,
        .right => 0x27,
        .down => 0x28,
        .f1 => 0x70,
        .f2 => 0x71,
        .f3 => 0x72,
        .f4 => 0x73,
        .f5 => 0x74,
        .f6 => 0x75,
        .f7 => 0x76,
        .f8 => 0x77,
        .f9 => 0x78,
        .f10 => 0x79,
        .f11 => 0x7A,
        .f12 => 0x7B,
    };
}

/// The key of a character on a US keyboard, with Shift in bit 8. Shortcuts keep
/// these keys on layouts without Latin letters.
fn usKey(c: u21) ?u16 {
    const shifted = 0x100;
    return switch (c) {
        'a'...'z' => @intCast(c - 'a' + 'A'),
        'A'...'Z' => @intCast(c | shifted),
        '0'...'9', ' ' => @intCast(c),
        ';' => 0xBA,
        '=' => 0xBB,
        ',' => 0xBC,
        '-' => 0xBD,
        '.' => 0xBE,
        '/' => 0xBF,
        '`' => 0xC0,
        '[' => 0xDB,
        '\\' => 0xDC,
        ']' => 0xDD,
        '\'' => 0xDE,
        ':' => 0xBA | shifted,
        '+' => 0xBB | shifted,
        '<' => 0xBC | shifted,
        '_' => 0xBD | shifted,
        '>' => 0xBE | shifted,
        '?' => 0xBF | shifted,
        '~' => 0xC0 | shifted,
        '{' => 0xDB | shifted,
        '|' => 0xDC | shifted,
        '}' => 0xDD | shifted,
        '"' => 0xDE | shifted,
        ')' => '0' | shifted,
        '!' => '1' | shifted,
        '@' => '2' | shifted,
        '#' => '3' | shifted,
        '$' => '4' | shifted,
        '%' => '5' | shifted,
        '^' => '6' | shifted,
        '&' => '7' | shifted,
        '*' => '8' | shifted,
        '(' => '9' | shifted,
        else => null,
    };
}

/// The presses of a shortcut. `on_layout` is what VkKeyScanExW says about the
/// character: the key in the low byte, Shift, Ctrl and Alt in bits 8 to 10, -1
/// when the layout does not have it. Null when no key makes the character.
pub fn chord(combo: desktop.Combo, on_layout: i16, out: *[8]Input) ?[]Input {
    const key: u16 = switch (combo.key) {
        .named => |name| namedKey(name),
        .char => |c| if (on_layout != -1) @bitCast(on_layout) else usKey(c) orelse return null,
    };
    const Mod = struct { vk: u16, on: bool };
    // The command key of a Mac is Ctrl here.
    const mods = [_]Mod{
        .{ .vk = vk_ctrl, .on = combo.mods.ctrl or combo.mods.super or key & 0x200 != 0 },
        .{ .vk = vk_alt, .on = combo.mods.alt or key & 0x400 != 0 },
        .{ .vk = vk_shift, .on = combo.mods.shift or key & 0x100 != 0 },
    };
    var n: usize = 0;
    for (mods) |m| if (m.on) {
        out[n] = press(m.vk, false);
        n += 1;
    };
    out[n] = press(key & 0xFF, false);
    out[n + 1] = press(key & 0xFF, true);
    n += 2;
    var i: usize = mods.len;
    while (i > 0) {
        i -= 1;
        if (!mods[i].on) continue;
        out[n] = press(mods[i].vk, true);
        n += 1;
    }
    return out[0..n];
}

pub const Button = enum { left, right, middle };

fn button(which: Button, let_go: bool) Input {
    const flag: u32 = switch (which) {
        .left => 0x2,
        .right => 0x8,
        .middle => 0x20,
    };
    return .{ .kind = kind_mouse, .data = .{ .mouse = .{ .flags = if (let_go) flag << 1 else flag } } };
}

/// The button that acts as `which` when the person has swapped them.
pub fn swapped(which: Button, on: bool) Button {
    if (!on) return which;
    return switch (which) {
        .left => .right,
        .right => .left,
        .middle => .middle,
    };
}

/// All screens together, in pixels. The first may start below zero.
pub const Area = struct { x: i32, y: i32, w: i32, h: i32 };

pub const Spot = struct { x: i32, y: i32 };

/// A pixel, or null when it is on no screen.
pub fn spot(x: f64, y: f64, area: Area) ?Spot {
    const px = @floor(x);
    const py = @floor(y);
    const left: f64 = @floatFromInt(area.x);
    const top: f64 = @floatFromInt(area.y);
    const w: f64 = @floatFromInt(area.w);
    const h: f64 = @floatFromInt(area.h);
    if (!(px >= left and py >= top and px < left + w and py < top + h)) return null;
    return .{ .x = @intFromFloat(px), .y = @intFromFloat(py) };
}

/// Aims at the middle of the pixel, so rounding never lands on its neighbor.
fn share(p: i32, start: i32, size: i32) i32 {
    const at: i64 = @as(i64, p) - start;
    return @intCast(@divFloor(at * 65536 + 32768, @max(size, 1)));
}

pub fn move(to: Spot, area: Area) Input {
    return .{ .kind = kind_mouse, .data = .{ .mouse = .{
        .dx = share(to.x, area.x, area.w),
        .dy = share(to.y, area.y, area.h),
        .flags = moved | absolute | whole_desktop,
    } } };
}

pub fn down(which: Button) Input {
    return button(which, false);
}

pub fn up(which: Button) Input {
    return button(which, true);
}

/// Move there and press `times` times, in one go.
pub fn click(to: Spot, area: Area, which: Button, times: usize, out: *[5]Input) []Input {
    out[0] = move(to, area);
    var n: usize = 1;
    for (0..@min(times, 2)) |_| {
        out[n] = down(which);
        out[n + 1] = up(which);
        n += 2;
    }
    return out[0..n];
}

/// Wheel turns in whole notches of 120, because some programs count events and
/// not distance. Positive is up, or right with `sideways`.
pub fn wheel(amount: f64, sideways: bool, out: []Input) []Input {
    if (std.math.isNan(amount)) return out[0..0];
    var left: i32 = @intFromFloat(std.math.clamp(amount, -12000, 12000));
    var n: usize = 0;
    while (left != 0 and n < out.len) : (n += 1) {
        const step: i32 = std.math.clamp(left, -120, 120);
        out[n] = .{ .kind = kind_mouse, .data = .{ .mouse = .{ .data = @bitCast(step), .flags = if (sideways) wheel_right else wheel_up } } };
        left -= step;
    }
    return out[0..n];
}

const buttons_down = 0x2 | 0x8 | 0x20;
const buttons_up = buttons_down << 1;

/// What lets go of everything `sent` holds down, last pressed first.
pub fn release(sent: []const Input, out: *[8]Input) []Input {
    var n: usize = 0;
    for (sent) |in| {
        if (in.kind == kind_key) {
            if (in.data.key.flags & key_up != 0) {
                n = drop(out, n, in);
            } else if (n < out.len) {
                out[n] = in;
                out[n].data.key.flags |= key_up;
                n += 1;
            }
        } else {
            const flags = in.data.mouse.flags;
            if (flags & buttons_up != 0) {
                n = drop(out, n, in);
            } else if (flags & buttons_down != 0 and n < out.len) {
                out[n] = .{ .kind = kind_mouse, .data = .{ .mouse = .{ .flags = (flags & buttons_down) << 1 } } };
                n += 1;
            }
        }
    }
    std.mem.reverse(Input, out[0..n]);
    return out[0..n];
}

fn drop(held: *[8]Input, n: usize, in: Input) usize {
    var i = n;
    while (i > 0) {
        i -= 1;
        const h = held[i];
        if (h.kind != in.kind) continue;
        const same = if (in.kind == kind_key)
            h.data.key.vk == in.data.key.vk and h.data.key.scan == in.data.key.scan
        else
            h.data.mouse.flags & in.data.mouse.flags != 0;
        if (!same) continue;
        std.mem.copyForwards(Input, held[i .. n - 1], held[i + 1 .. n]);
        return n - 1;
    }
    return n;
}

pub const Role = enum { Button, CheckBox, ComboBox, Edit, Hyperlink, ListItem, MenuItem, RadioButton, Slider, TabItem, Text, TreeItem, DataItem, Document, SplitButton, Password };

pub const Kind = struct { id: i32, role: Role };

/// The kinds of control a scene lists, with their UIA_*ControlTypeId.
pub const kinds = [_]Kind{
    .{ .id = 50000, .role = .Button },
    .{ .id = 50002, .role = .CheckBox },
    .{ .id = 50003, .role = .ComboBox },
    .{ .id = 50004, .role = .Edit },
    .{ .id = 50005, .role = .Hyperlink },
    .{ .id = 50007, .role = .ListItem },
    .{ .id = 50011, .role = .MenuItem },
    .{ .id = 50013, .role = .RadioButton },
    .{ .id = 50015, .role = .Slider },
    .{ .id = 50019, .role = .TabItem },
    .{ .id = 50020, .role = .Text },
    .{ .id = 50024, .role = .TreeItem },
    .{ .id = 50029, .role = .DataItem },
    .{ .id = 50030, .role = .Document },
    .{ .id = 50031, .role = .SplitButton },
};

pub fn role(control_type: i32, password: bool) ?Role {
    for (kinds) |k| if (k.id == control_type) return if (password) .Password else k.role;
    return null;
}

/// These matter without a name, because one can type in them.
pub fn nameless(r: Role) bool {
    return r == .Edit or r == .Document or r == .Password;
}

pub fn hasValue(r: Role) bool {
    return r == .Edit or r == .Document or r == .ComboBox;
}

/// Without the space around it.
pub fn trim(text: []const u16) []const u16 {
    var a: usize = 0;
    var b = text.len;
    while (a < b and blank(text[a])) a += 1;
    while (b > a and blank(text[b - 1])) b -= 1;
    return text[a..b];
}

fn blank(u: u16) bool {
    return switch (u) {
        0...' ', 0x85, 0xA0, 0x2000...0x200B, 0x2028, 0x2029, 0x202F, 0x205F, 0x3000, 0xFEFF => true,
        else => false,
    };
}

/// At most `max` units, and never half of a pair.
pub fn cut(text: []const u16, max: usize) []const u16 {
    if (text.len <= max) return text;
    const split = max > 0 and text[max - 1] & 0xFC00 == 0xD800 and text[max] & 0xFC00 == 0xDC00;
    return text[0 .. max - @intFromBool(split)];
}

/// UTF-8 for the answer. Half a pair, which Windows allows, becomes U+FFFD.
pub fn utf8(arena: std.mem.Allocator, text: []const u16) error{OutOfMemory}![]const u8 {
    const out = try arena.alloc(u8, text.len * 3);
    var n: usize = 0;
    var i: usize = 0;
    while (i < text.len) : (i += 1) {
        var c: u21 = text[i];
        if (c & 0xF800 == 0xD800) {
            if (c < 0xDC00 and i + 1 < text.len and text[i + 1] & 0xFC00 == 0xDC00) {
                i += 1;
                c = 0x10000 + ((c & 0x3FF) << 10) + (text[i] & 0x3FF);
            } else c = 0xFFFD;
        }
        n += std.unicode.utf8Encode(c, out[n..]) catch unreachable;
    }
    return out[0..n];
}

const t = std.testing;

fn expectKey(in: Input, vk: u16, scan: u16, flags: u32) !void {
    try t.expectEqual(@as(u32, 1), in.kind);
    try t.expectEqual(Key{ .vk = vk, .scan = scan, .flags = flags }, in.data.key);
}

test "text becomes key presses, with emoji as a pair" {
    var typing = Typing.init("a\r\n\té😀\x1b").?;
    var buf: [Typing.part]Input = undefined;
    const got = typing.next(&buf).?;
    const want = [_][3]u16{ .{ 0, 'a', 4 }, .{ 0x0D, 0, 0 }, .{ 0x09, 0, 0 }, .{ 0, 0xE9, 4 }, .{ 0, 0xD83D, 4 }, .{ 0, 0xDE00, 4 } };
    try t.expectEqual(want.len * 2, got.len);
    for (want, 0..) |w, i| {
        try expectKey(got[i * 2], w[0], w[1], w[2]);
        try expectKey(got[i * 2 + 1], w[0], w[1], w[2] | 2);
    }
    try t.expect(typing.next(&buf) == null);
    try t.expect(Typing.init("\xff") == null);
}

test "long text comes in parts and loses nothing" {
    const text: [100][5]u8 = @splat("x😀".*);
    var typing = Typing.init(std.mem.asBytes(&text)).?;
    var buf: [Typing.part]Input = undefined;
    var n: usize = 0;
    while (typing.next(&buf)) |part| {
        try t.expect(part[0].data.key.scan & 0xFC00 != 0xDC00);
        n += part.len;
    }
    try t.expectEqual(@as(usize, 600), n);
}

test "shortcuts follow the layout" {
    var buf: [8]Input = undefined;
    // Ctrl+T, from the layout and from a layout without Latin letters.
    for ([_]i16{ 'T', -1 }) |scan| {
        const got = chord(desktop.parseCombo("cmd+t").?, scan, &buf).?;
        try t.expectEqual(@as(usize, 4), got.len);
        try expectKey(got[0], vk_ctrl, 0, 0);
        try expectKey(got[1], 'T', 0, 0);
        try expectKey(got[2], 'T', 0, 2);
        try expectKey(got[3], vk_ctrl, 0, 2);
    }
    // A German slash is Shift+7.
    const slash = chord(desktop.parseCombo("ctrl+/").?, 0x100 | '7', &buf).?;
    try t.expectEqual(@as(usize, 6), slash.len);
    try expectKey(slash[1], vk_shift, 0, 0);
    try expectKey(slash[2], '7', 0, 0);
    // A German @ is AltGr+Q, which is Ctrl and Alt.
    const at = chord(desktop.parseCombo("@").?, 0x600 | 'Q', &buf).?;
    try expectKey(at[0], vk_ctrl, 0, 0);
    try expectKey(at[1], vk_alt, 0, 0);
    try expectKey(at[2], 'Q', 0, 0);
    // The most a shortcut can be fits.
    try t.expectEqual(@as(usize, 8), chord(desktop.parseCombo("ctrl+alt+shift+f5").?, -1, &buf).?.len);
    try expectKey(chord(desktop.parseCombo("home").?, -1, &buf).?[0], 0x24, 0, 1);
    try t.expect(chord(desktop.parseCombo("cmd+é").?, -1, &buf) == null);
}

test "every shortcut lets go of what it holds" {
    var buf: [8]Input = undefined;
    var back: [8]Input = undefined;
    const all = chord(desktop.parseCombo("ctrl+alt+shift+a").?, -1, &buf).?;
    try t.expectEqual(@as(usize, 0), release(all, &back).len);
    // Cut off after the key went down.
    const some = release(all[0..4], &back);
    try t.expectEqual(@as(usize, 4), some.len);
    try expectKey(some[0], 'A', 0, 2);
    try expectKey(some[3], vk_ctrl, 0, 2);
    const drag = [_]Input{down(.left)};
    try t.expectEqual(@as(u32, 0x4), release(&drag, &back)[0].data.mouse.flags);
}

test "a pixel is hit on every screen" {
    const areas = [_]Area{ .{ .x = 0, .y = 0, .w = 1920, .h = 1080 }, .{ .x = -2560, .y = -300, .w = 8960, .h = 2460 }, .{ .x = -1, .y = 0, .w = 1366, .h = 768 } };
    for (areas) |a| {
        var x = a.x;
        while (x < a.x + a.w) : (x += 1) {
            const n: i64 = move(.{ .x = x, .y = a.y }, a).data.mouse.dx;
            try t.expect(n >= 0 and n <= 65535);
            // Both ways Windows is said to turn it back into a pixel.
            for ([_]i64{ 65535, 65536 }) |whole| try t.expectEqual(@as(i64, x), a.x + @divFloor(n * a.w, whole));
        }
    }
    try t.expectEqual(Spot{ .x = -2560, .y = 0 }, spot(-2560, 0.6, areas[1]).?);
    for ([_]f64{ 1920, -1, 1e300, std.math.nan(f64), -std.math.inf(f64) }) |bad| try t.expect(spot(bad, 5, areas[0]) == null);
}

test "clicks and wheel turns" {
    var buf: [5]Input = undefined;
    const area: Area = .{ .x = 0, .y = 0, .w = 100, .h = 100 };
    const twice = click(.{ .x = 1, .y = 1 }, area, .left, 2, &buf);
    try t.expectEqual(@as(usize, 5), twice.len);
    for ([_]u32{ 0xC001, 2, 4, 2, 4 }, twice) |flags, in| try t.expectEqual(flags, in.data.mouse.flags);
    try t.expectEqual(Button.right, swapped(.left, true));
    var turns: [100]Input = undefined;
    const back = wheel(-300, false, &turns);
    try t.expectEqual(@as(usize, 3), back.len);
    try t.expectEqual(@as(u32, @bitCast(@as(i32, -120))), back[0].data.mouse.data);
    try t.expectEqual(@as(u32, @bitCast(@as(i32, -60))), back[2].data.mouse.data);
    try t.expectEqual(@as(usize, 100), wheel(-1e300, true, &turns).len);
}

test "roles and names" {
    try t.expectEqual(Role.Hyperlink, role(50005, false).?);
    try t.expectEqual(Role.Password, role(50004, true).?);
    try t.expect(role(50033, false) == null);
    var arena = std.heap.ArenaAllocator.init(t.allocator);
    defer arena.deinit();
    const text = std.unicode.utf8ToUtf16LeStringLiteral(" \u{a0}ab😀\n");
    try t.expectEqualStrings("ab😀", try utf8(arena.allocator(), trim(text)));
    try t.expectEqualStrings("ab", try utf8(arena.allocator(), cut(trim(text), 3)));
    try t.expectEqualStrings("\u{fffd}x", try utf8(arena.allocator(), &.{ 0xD83D, 'x' }));
}
