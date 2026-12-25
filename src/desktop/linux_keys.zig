//! Keysyms, and which key of the person's layout gives which character. Pure.

const std = @import("std");
const desktop = @import("desktop.zig");

/// libxkbcommon knows every keysym there is. Without it, the tables below
/// cover the scripts whose layouts do not use the general Unicode form.
pub const Xkb = struct {
    xkb_utf32_to_keysym: *const fn (u32) callconv(.c) u32,
    xkb_keysym_to_utf32: *const fn (u32) callconv(.c) u32,
};
pub var xkb: ?Xkb = null;

pub const shift = 0xffe1;
pub const ctrl = 0xffe3;
pub const alt = 0xffe9;
pub const super = 0xffeb;
pub const level3 = 0xfe03;

pub fn named(key: desktop.Named) u32 {
    return switch (key) {
        .enter => 0xff0d,
        .tab => 0xff09,
        .space => 0x20,
        .backspace => 0xff08,
        .delete => 0xffff,
        .escape => 0xff1b,
        .home => 0xff50,
        .end => 0xff57,
        .page_up => 0xff55,
        .page_down => 0xff56,
        .left => 0xff51,
        .up => 0xff52,
        .right => 0xff53,
        .down => 0xff54,
        else => 0xffbe + @as(u32, @backingInt(key)) - @backingInt(desktop.Named.f1),
    };
}

pub fn of(key: desktop.Key) u32 {
    return switch (key) {
        .named => |n| named(n),
        .char => |c| fromChar(c),
    };
}

// The Cyrillic keysyms follow KOI8-R, from 0x6c0 for the small letters.
const koi8 = "юабцдефгхийклмнопярстужвьызшэщчъ";

pub fn fromChar(c: u21) u32 {
    switch (c) {
        '\n', '\r' => return 0xff0d,
        '\t' => return 0xff09,
        0x20...0x7e, 0xa0...0xff => return c,
        else => {},
    }
    if (xkb) |x| {
        const sym = x.xkb_utf32_to_keysym(c);
        if (sym != 0) return sym;
    }
    switch (c) {
        0x60c, 0x61b, 0x61f, 0x621...0x63a, 0x640...0x652 => return 0x5ac + @as(u32, c) - 0x60c,
        0x5d0...0x5ea => return 0xce0 + @as(u32, c) - 0x5d0,
        'ё' => return 0x6a3,
        'Ё' => return 0x6b3,
        0x410...0x44f => {
            const small: u21 = if (c < 0x430) c + 0x20 else c;
            var it = std.unicode.Utf8View.initUnchecked(koi8).iterator();
            var i: u32 = 0;
            while (it.nextCodepoint()) |k| : (i += 1) if (k == small) return (if (c < 0x430) @as(u32, 0x6e0) else 0x6c0) + i;
        },
        else => {},
    }
    return 0x0100_0000 | @as(u32, c);
}

/// The character a keysym writes, or null for keys such as Shift. The number
/// pad is left out: what it writes depends on Num Lock.
pub fn toChar(sym: u32) ?u21 {
    switch (sym) {
        0x20...0x7e, 0xa0...0xff => return @intCast(sym),
        0xff00...0xffff, 0 => return null,
        0x0100_0100...0x0110_ffff => return @intCast(sym - 0x0100_0000),
        else => {},
    }
    if (xkb) |x| {
        const c = x.xkb_keysym_to_utf32(sym);
        return if (c >= 0x20 and c <= 0x10ffff) @intCast(c) else null;
    }
    return switch (sym) {
        0x5ac...0x5f2 => @intCast(sym - 0x5ac + 0x60c),
        0xce0...0xcfa => @intCast(sym - 0xce0 + 0x5d0),
        0x6a3 => 'ё',
        0x6b3 => 'Ё',
        0x6c0...0x6ff => {
            var it = std.unicode.Utf8View.initUnchecked(koi8).iterator();
            var i: u32 = 0;
            while (it.nextCodepoint()) |k| : (i += 1) if (i == (sym - 0x6c0) % 32) return if (sym >= 0x6e0) k - 0x20 else k;
            return null;
        },
        else => null,
    };
}

pub const groups = 4;
pub const levels = 4;

/// Where a character is: the key, the layout it is on and the modifiers.
pub const Place = struct { code: u8, group: u8, shift: bool, level3: bool };

/// All keysyms of the keyboard: one block of `groups * levels` for each key.
pub const Layout = struct {
    first: u8,
    syms: []const u32,
    group: u8 = 0,
    caps: bool = false,

    fn key(l: Layout, i: usize) *const [groups * levels]u32 {
        return l.syms[i * groups * levels ..][0 .. groups * levels];
    }

    pub fn count(l: Layout) usize {
        return l.syms.len / (groups * levels);
    }

    /// A key with fewer layouts than the keyboard starts over, so Enter works
    /// in all of them.
    fn row(l: Layout, i: usize, group: u8) ?*const [levels]u32 {
        const k = l.key(i);
        var n: usize = groups;
        while (n > 0 and std.mem.allEqual(u32, k[(n - 1) * levels ..][0..levels], 0)) n -= 1;
        if (n == 0) return null;
        return k[(group % n) * levels ..][0..levels];
    }

    /// The key for a keysym: on the layout in use when it has one, else on
    /// another layout the person has.
    pub fn find(l: Layout, sym: u32) ?Place {
        for (0..groups) |g| {
            if (l.findIn(sym, @intCast((l.group + g) % groups))) |p| return p;
        }
        return null;
    }

    fn findIn(l: Layout, sym: u32, group: u8) ?Place {
        const c = toChar(sym);
        for (0..levels) |level| for (0..l.count()) |i| {
            const r = l.row(i, group) orelse continue;
            if (r[level] == 0 or (r[level] != sym and (c == null or toChar(r[level]) != c))) continue;
            // Caps Lock turns Shift around, but only on letters.
            const turned = l.caps and level < 2 and isPair(r[0], r[1]);
            return .{ .code = @intCast(l.first + i), .group = group, .shift = (level % 2 == 1) != turned, .level3 = level >= 2 };
        };
        return null;
    }

    /// Keys that write nothing on any layout, free to borrow.
    pub fn spare(l: Layout, out: []u8) []u8 {
        var n: usize = 0;
        for (0..l.count()) |i| {
            if (n == out.len) break;
            if (!std.mem.allEqual(u32, l.key(i), 0)) continue;
            out[n] = @intCast(l.first + i);
            n += 1;
        }
        return out[0..n];
    }
};

fn isPair(low: u32, high: u32) bool {
    if (low == high) return false;
    const a = toChar(low) orelse return false;
    const b = toChar(high) orelse return false;
    return switch (a) {
        'a'...'z', 0xe0...0xf6, 0xf8...0xfe, 0x3b1...0x3c9, 0x430...0x44f => b == a - 0x20,
        0x450...0x45f => b == a - 0x50,
        0x100...0x17f => b + 1 == a,
        else => false,
    };
}

/// The key with this letter on a Latin keyboard, for `ctrl+c` when no layout
/// of the person has a `c`. Apps look at the key then, not at the letter.
pub fn latinKey(c: u21) ?u8 {
    const rows = [_]struct { first: u8, keys: []const u8 }{
        .{ .first = 10, .keys = "1234567890-=" },
        .{ .first = 24, .keys = "qwertyuiop[]" },
        .{ .first = 38, .keys = "asdfghjkl;'`" },
        .{ .first = 51, .keys = "\\zxcvbnm,./" },
    };
    if (c > 0x7f) return null;
    for (rows) |r| if (std.mem.findScalar(u8, r.keys, @intCast(c))) |i| return r.first + @as(u8, @intCast(i));
    return null;
}

const t = std.testing;

test "keysyms of names and characters" {
    try t.expectEqual(0xff0d, named(.enter));
    try t.expectEqual(0xffc9, named(.f12));
    try t.expectEqual('+', fromChar('+'));
    try t.expectEqual(0xe9, fromChar('é'));
    try t.expectEqual(0x5c7, fromChar('ا'));
    try t.expectEqual(0x5ea, fromChar('ي'));
    try t.expectEqual(0x6c1, fromChar('а'));
    try t.expectEqual(0x6e1, fromChar('А'));
    try t.expectEqual(0x6d1, fromChar('я'));
    try t.expectEqual(0x0101f600, fromChar('😀'));
    try t.expectEqual(0x010020ac, fromChar('€'));
    var it = (try std.unicode.Utf8View.init("aZéاييяЯёЁש😀€")).iterator();
    while (it.nextCodepoint()) |c| try t.expectEqual(c, toChar(fromChar(c)).?);
    try t.expectEqual(null, toChar(shift));
}

/// A small keyboard: Latin or Arabic first, then the other one.
fn board(comptime swap: bool) [6 * 16]u32 {
    var s: [6 * 16]u32 = @splat(0);
    const la = [_]u32{ 'c', 'C', 0xa9, 0, 'e', 'E', 0x20ac + 0x0100_0000, 0, '1', '!', 0, 0 };
    const ar = [_]u32{ 0x5c4, 0x5de, 0, 0, 0x5cb, 0x5f0, 0, 0, '1', '!', 0, 0 };
    for (0..3) |k| for (0..4) |v| {
        s[k * 16 + v] = if (swap) ar[k * 4 + v] else la[k * 4 + v];
        s[k * 16 + 4 + v] = if (swap) la[k * 4 + v] else ar[k * 4 + v];
    };
    s[3 * 16] = 0xff0d;
    s[4 * 16] = 0xffb1; // The number pad's 1.
    return s;
}

test "a character is found with its modifiers" {
    const syms = board(false);
    const l: Layout = .{ .first = 54, .syms = &syms };
    try t.expectEqual(Place{ .code = 54, .group = 0, .shift = false, .level3 = false }, l.find('c').?);
    try t.expectEqual(Place{ .code = 54, .group = 0, .shift = true, .level3 = false }, l.find('C').?);
    try t.expectEqual(Place{ .code = 55, .group = 0, .shift = false, .level3 = true }, l.find(fromChar('€')).?);
    try t.expectEqual(56, l.find('1').?.code);
    try t.expectEqual(null, l.find('z'));
}

test "caps lock turns shift around on letters only" {
    const syms = board(false);
    const l: Layout = .{ .first = 54, .syms = &syms, .caps = true };
    try t.expect(l.find('c').?.shift);
    try t.expect(!l.find('C').?.shift);
    try t.expect(!l.find('1').?.shift);
    try t.expect(l.find('!').?.shift);
}

test "a latin letter is found under an arabic layout" {
    const syms = board(true);
    const l: Layout = .{ .first = 54, .syms = &syms };
    try t.expectEqual(Place{ .code = 54, .group = 1, .shift = false, .level3 = false }, l.find('c').?);
    try t.expectEqual(0, l.find(fromChar('ؤ')).?.group);
    const second: Layout = .{ .first = 54, .syms = &syms, .group = 1 };
    try t.expectEqual(1, second.find('c').?.group);
    try t.expectEqual(57, second.find(0xff0d).?.code);
    try t.expectEqual(54, latinKey('c').?);
    try t.expectEqual(24, latinKey('q').?);
    try t.expectEqual(58, latinKey('m').?);
    try t.expectEqual(null, latinKey('é'));
}

test "only empty keys are spare" {
    const syms = board(false);
    var buf: [8]u8 = undefined;
    try t.expectEqualSlices(u8, &.{59}, (Layout{ .first = 54, .syms = &syms }).spare(&buf));
}
