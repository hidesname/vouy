//! What Vouy's pointer looks like and how it moves, without Windows. The shape
//! is the one of `VouyPointer` in app/apple/glide_hud.swift: a soft rounded blue
//! arrow with a white edge, and a pill beside it while there is something to say.

const std = @import("std");

const arrow = [_][2]f32{ .{ 5.5, 5.5 }, .{ 22, 11.5 }, .{ 14.5, 14.5 }, .{ 11.5, 22 } };
const edge = 6.5;
const body = 3.75;
const ring = 18;
const pill_h = 24;
/// Room left and right of the words in the pill.
pub const pill_pad = 11;
pub const longest_words = 240;

const white = [3]f32{ 255, 255, 255 };
const blue = [3]f32{ 46, 122, 255 };

/// Left, top, right and bottom from the tip, in pixels.
pub const Box = struct {
    l: i32,
    t: i32,
    r: i32,
    b: i32,

    pub fn width(b: Box) i32 {
        return b.r - b.l;
    }
    pub fn height(b: Box) i32 {
        return b.b - b.t;
    }
};

pub const Look = struct {
    scale: f32,
    /// Width of the words in pixels. 0 for no pill.
    words: i32 = 0,
    /// The pill sits left of or above the tip when there is no room.
    left: bool = false,
    above: bool = false,

    pub fn pill(l: Look) ?Box {
        if (l.words <= 0) return null;
        const w = l.words + 2 * px(pill_pad * l.scale);
        const h = px(pill_h * l.scale);
        const x = if (l.left) -w - px(6 * l.scale) else px(26 * l.scale);
        const y = if (l.above) -h - px(8 * l.scale) else px(24 * l.scale);
        return .{ .l = x, .t = y, .r = x + w, .b = y + h };
    }

    /// The whole picture: the arrow, the ring of a click, and the pill.
    pub fn box(l: Look) Box {
        const near = px((ring + 1) * l.scale);
        const far = px((22 + edge + 1) * l.scale);
        var all: Box = .{ .l = -near, .t = -near, .r = far, .b = far };
        if (l.pill()) |p| all = .{ .l = @min(all.l, p.l), .t = @min(all.t, p.t), .r = @max(all.r, p.r), .b = @max(all.b, p.b) };
        return all;
    }
};

pub fn px(v: f32) i32 {
    return @intFromFloat(@ceil(v));
}

/// Lays one color over a pixel with premultiplied alpha, 0xAARRGGBB.
fn over(dst: *u32, color: [3]f32, alpha: f32) void {
    if (alpha <= 0) return;
    const a = @min(alpha, 1);
    const old = dst.*;
    var out: u32 = 0;
    const parts = [4]f32{ 255, color[0], color[1], color[2] };
    for (parts, [4]u5{ 24, 16, 8, 0 }) |c, shift| {
        const was: f32 = @floatFromInt((old >> shift) & 0xFF);
        out |= @as(u32, @intFromFloat(@min(c * a + was * (1 - a) + 0.5, 255))) << shift;
    }
    dst.* = out;
}

/// How far a point is from the arrow without its rounding. Below 0 inside.
fn reach(x: f32, y: f32) f32 {
    var best: f32 = std.math.inf(f32);
    var inside = false;
    var b = arrow[arrow.len - 1];
    for (arrow) |a| {
        const ex = b[0] - a[0];
        const ey = b[1] - a[1];
        const k = std.math.clamp(((x - a[0]) * ex + (y - a[1]) * ey) / (ex * ex + ey * ey), 0, 1);
        best = @min(best, std.math.hypot(x - a[0] - ex * k, y - a[1] - ey * k));
        if ((a[1] > y) != (b[1] > y) and x < ex * (y - a[1]) / ey + a[0]) inside = !inside;
        b = a;
    }
    return if (inside) -best else best;
}

fn middle(v: i32) f32 {
    return @as(f32, @floatFromInt(v)) + 0.5;
}

/// Paints everything. `ripple` is how far the ring of a click is, 0 to 1.
/// `words` says how much of each pixel the letters cover: rows as wide as the
/// words and as high as the pill.
pub fn paint(pixels: []u32, look: Look, ripple: ?f32, words: []const u8) void {
    const all = look.box();
    const w: usize = @intCast(all.width());
    @memset(pixels, 0);
    const s = look.scale;
    if (look.pill()) |p| {
        const half = @as(f32, @floatFromInt(p.height())) / 2;
        const from = @as(f32, @floatFromInt(p.l)) + half;
        const to = @as(f32, @floatFromInt(p.r)) - half;
        const mid = @as(f32, @floatFromInt(p.t)) + half;
        const pad = px(pill_pad * s);
        var y = p.t;
        while (y < p.b) : (y += 1) {
            var x = p.l;
            while (x < p.r) : (x += 1) {
                const cx = middle(x);
                const nearest = @min(@max(cx, from), @max(from, to));
                const d = std.math.hypot(cx - nearest, middle(y) - mid) - half;
                const at = &pixels[@as(usize, @intCast(y - all.t)) * w + @as(usize, @intCast(x - all.l))];
                over(at, blue, std.math.clamp(0.5 - d, 0, 1));
                const col = x - p.l - pad;
                if (col < 0 or col >= look.words) continue;
                const cover = words[@intCast((y - p.t) * look.words + col)];
                over(at, white, @as(f32, @floatFromInt(cover)) / 255);
            }
        }
    }
    const near = px((ring + 1) * s);
    const far = px((22 + edge + 1) * s);
    var y = -near;
    while (y < far) : (y += 1) {
        var x = -near;
        while (x < far) : (x += 1) {
            const cx = middle(x);
            const cy = middle(y);
            const at = &pixels[@as(usize, @intCast(y - all.t)) * w + @as(usize, @intCast(x - all.l))];
            if (ripple) |r| {
                const size = ring * s * (0.35 + 0.65 * ease(r));
                over(at, blue, 0.4 * (1 - ease(r)) * std.math.clamp(size - std.math.hypot(cx, cy) + 0.5, 0, 1));
            }
            const d = reach(cx / s, cy / s) * s;
            over(at, white, std.math.clamp(edge * s - d + 0.5, 0, 1));
            over(at, blue, std.math.clamp(body * s - d + 0.5, 0, 1));
        }
    }
}

/// Fast at first, then slower.
pub fn ease(k: f32) f32 {
    const rest = 1 - std.math.clamp(k, 0, 1);
    return 1 - rest * rest * rest * rest;
}

pub const glide_ms = 180;
pub const ripple_ms = 280;

/// Where the pointer is `ms` after it left.
pub fn between(from: i32, to: i32, ms: f32) i32 {
    const a: f32 = @floatFromInt(from);
    const b: f32 = @floatFromInt(to);
    return @intFromFloat(@round(a + (b - a) * ease(ms / glide_ms)));
}

const t = std.testing;

fn pixel(pixels: []const u32, look: Look, x: i32, y: i32) u32 {
    const b = look.box();
    return pixels[@intCast((y - b.t) * b.width() + x - b.l)];
}

test "the arrow is blue with a white edge and nothing around it" {
    for ([_]f32{ 1, 1.5, 2 }) |scale| {
        const look: Look = .{ .scale = scale };
        const b = look.box();
        const pixels = try t.allocator.alloc(u32, @intCast(b.width() * b.height()));
        defer t.allocator.free(pixels);
        paint(pixels, look, null, &.{});
        const tip: i32 = @intFromFloat(12 * scale);
        try t.expectEqual(@as(u32, 0xFF2E7AFF), pixel(pixels, look, tip, tip));
        try t.expectEqual(@as(u32, 0xFFFFFFFF), pixel(pixels, look, @intFromFloat(5 * scale), 0));
        try t.expectEqual(@as(u32, 0), pixel(pixels, look, -5, -5));
        // The edge is not cut off by the window.
        var x = b.l;
        while (x < b.r) : (x += 1) {
            try t.expectEqual(@as(u32, 0), pixel(pixels, look, x, b.t));
            try t.expectEqual(@as(u32, 0), pixel(pixels, look, x, b.b - 1));
        }
        // Color never exceeds alpha, or Windows draws bright specks.
        for (pixels) |p| for ([_]u5{ 0, 8, 16 }) |c| try t.expect((p >> c) & 0xFF <= p >> 24);
    }
}

test "the pill turns to where there is room and holds the words" {
    const words: [40 * 24]u8 = @splat(255);
    for ([_]bool{ false, true }) |flip| {
        const look: Look = .{ .scale = 1, .words = 40, .left = flip, .above = flip };
        const p = look.pill().?;
        const b = look.box();
        try t.expect(p.l >= b.l and p.r <= b.r and p.t >= b.t and p.b <= b.b);
        const pixels = try t.allocator.alloc(u32, @intCast(b.width() * b.height()));
        defer t.allocator.free(pixels);
        paint(pixels, look, 0.5, &words);
        try t.expectEqual(@as(u32, 0xFFFFFFFF), pixel(pixels, look, p.l + pill_pad, p.t + 12));
        try t.expectEqual(@as(u32, 0xFF2E7AFF), pixel(pixels, look, p.l + pill_pad - 2, p.t + 12));
        try t.expect(pixel(pixels, look, -3, -3) != 0);
    }
}

test "it slows down and arrives" {
    try t.expectEqual(@as(i32, -40), between(-40, 900, 0));
    try t.expectEqual(@as(i32, 900), between(-40, 900, glide_ms));
    try t.expectEqual(@as(i32, 900), between(-40, 900, 5000));
    try t.expect(between(0, 1000, glide_ms / 2) > 900);
}
