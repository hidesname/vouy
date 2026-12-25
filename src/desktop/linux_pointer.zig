//! Vouy's own pointer on X11: a soft rounded blue arrow with a white edge, and
//! a label while there is something to say. It looks like `VouyPointer` in
//! `app/apple/glide_hud.swift`. A small window follows the place, on its own
//! thread and connection, and sleeps while nothing moves.

const std = @import("std");
const sys = @import("linux_sys.zig");
const x11 = @import("linux_x11.zig");
const c = std.c;

const glide_ms = 180;
const ripple_ms = 280;
/// Without news for this long, it goes.
const idle_ms = 12_000;

const Order = extern struct {
    kind: enum(u8) { point, hide, off, on },
    placed: bool = false,
    click: bool = false,
    len: u8 = 0,
    number: u32 = 0,
    x: f64 = 0,
    y: f64 = 0,
    label: [240]u8 = @splat(0),
};

var orders: [2]c_int = .{ -1, -1 };
var answers: [2]c_int = .{ -1, -1 };
var started = false;
var works = false;
var number: u32 = 0;

fn start() bool {
    if (started) return works;
    started = true;
    if (!x11.load()) return false;
    if (c.pipe(&orders) != 0 or c.pipe(&answers) != 0) return false;
    for (orders ++ answers) |fd| _ = c.fcntl(fd, 2, @as(c_int, 1)); // FD_CLOEXEC
    const thread = std.Thread.spawn(.{ .stack_size = 1024 * 1024 }, run, .{}) catch return false;
    thread.detach();
    works = true;
    return true;
}

fn give(order: Order) bool {
    if (!start()) return false;
    const bytes = std.mem.asBytes(&order);
    // Small writes to a pipe go whole.
    return c.write(orders[1], bytes, bytes.len) == bytes.len;
}

/// Glides to a place, or stays where it is without one.
pub fn point(place: ?[2]f64, label: []const u8, click: bool) bool {
    var o: Order = .{ .kind = .point, .click = click };
    if (place) |p| {
        o.placed = true;
        o.x = std.math.clamp(p[0], -32000, 32000);
        o.y = std.math.clamp(p[1], -32000, 32000);
    }
    var it = (std.unicode.Utf8View.init(label) catch std.unicode.Utf8View.initUnchecked("")).iterator();
    while (it.nextCodepointSlice()) |s| {
        if (it.i > o.label.len) break;
        // One line only.
        @memcpy(o.label[it.i - s.len ..][0..s.len], if (s[0] < ' ') " " else s);
        o.len = @intCast(it.i);
    }
    return give(o);
}

pub fn hide() void {
    if (started) _ = give(.{ .kind = .hide });
}

/// Takes the pointer off the screen for a picture, or puts it back. Returns
/// once that is done.
pub fn capturing(on: bool) void {
    if (!started or !works) return;
    number +%= 1;
    if (!give(.{ .kind = if (on) .off else .on, .number = number })) return;
    const end = sys.now() + 500;
    while (true) {
        var one = [_]c.pollfd{.{ .fd = answers[0], .events = 1, .revents = 0 }};
        const left = end - sys.now();
        if (left <= 0 or c.poll(&one, 1, @intCast(left)) <= 0) return;
        var got: u32 = 0;
        if (c.read(answers[0], std.mem.asBytes(&got), 4) != 4 or got == number) return;
    }
}

const Region = struct {
    XFixesQueryExtension: *const fn (*x11.Display, *c_int, *c_int) callconv(.c) c_int,
    XFixesQueryVersion: *const fn (*x11.Display, *c_int, *c_int) callconv(.c) c_int,
    XFixesCreateRegion: *const fn (*x11.Display, ?[*]const Rectangle, c_int) callconv(.c) c_ulong,
    XFixesDestroyRegion: *const fn (*x11.Display, c_ulong) callconv(.c) void,
    XFixesSetWindowShapeRegion: *const fn (*x11.Display, x11.Id, c_int, c_int, c_int, c_ulong) callconv(.c) void,
};
const Rectangle = extern struct { x: c_short, y: c_short, w: c_ushort, h: c_ushort };

/// Text needs Pango, which every desktop has. Without it there is no label.
const Pango = struct {
    cairo_image_surface_create_for_data: *const fn ([*]u8, c_int, c_int, c_int, c_int) callconv(.c) ?*anyopaque,
    cairo_surface_flush: *const fn (?*anyopaque) callconv(.c) void,
    cairo_surface_destroy: *const fn (?*anyopaque) callconv(.c) void,
    cairo_create: *const fn (?*anyopaque) callconv(.c) ?*anyopaque,
    cairo_destroy: *const fn (?*anyopaque) callconv(.c) void,
    cairo_set_source_rgba: *const fn (?*anyopaque, f64, f64, f64, f64) callconv(.c) void,
    cairo_move_to: *const fn (?*anyopaque, f64, f64) callconv(.c) void,
    pango_cairo_create_layout: *const fn (?*anyopaque) callconv(.c) ?*anyopaque,
    pango_cairo_show_layout: *const fn (?*anyopaque, ?*anyopaque) callconv(.c) void,
    pango_layout_set_text: *const fn (?*anyopaque, [*]const u8, c_int) callconv(.c) void,
    pango_layout_set_font_description: *const fn (?*anyopaque, ?*anyopaque) callconv(.c) void,
    pango_layout_set_width: *const fn (?*anyopaque, c_int) callconv(.c) void,
    pango_layout_set_ellipsize: *const fn (?*anyopaque, c_int) callconv(.c) void,
    pango_layout_set_single_paragraph_mode: *const fn (?*anyopaque, c_int) callconv(.c) void,
    pango_layout_get_pixel_size: *const fn (?*anyopaque, *c_int, *c_int) callconv(.c) void,
    pango_font_description_from_string: *const fn ([*:0]const u8) callconv(.c) ?*anyopaque,
    pango_font_description_set_absolute_size: *const fn (?*anyopaque, f64) callconv(.c) void,
    pango_font_description_free: *const fn (?*anyopaque) callconv(.c) void,
    g_object_unref: *const fn (?*anyopaque) callconv(.c) void,
};

// Drawing. Sizes are for a normal screen and grow with `scale`.

const Pixel = extern struct { b: u8 = 0, g: u8 = 0, r: u8 = 0, a: u8 = 0 };
const blue = [3]f32{ 0.18, 0.48, 1 };
const white = [3]f32{ 1, 1, 1 };
const arrow = [_][2]f32{ .{ 5.5, 5.5 }, .{ 22, 11.5 }, .{ 14.5, 14.5 }, .{ 11.5, 22 } };

/// A part of the screen around the tip, which is at 0,0.
const Area = struct {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,

    fn with(a: Area, b: Area) Area {
        return .{ .left = @min(a.left, b.left), .top = @min(a.top, b.top), .right = @max(a.right, b.right), .bottom = @max(a.bottom, b.bottom) };
    }
};
/// The arrow with its edge, and the ring of a click.
const small: Area = .{ .left = -19, .top = -19, .right = 30, .bottom = 30 };

/// The label's place, on the side where there is room.
fn tagArea(text_width: f32, tip: [2]f32, screen: [2]f32) Area {
    const w = text_width + 22;
    const left: f32 = if (tip[0] + 26 + w > screen[0]) -w - 6 else 26;
    const top: f32 = if (tip[1] + 50 > screen[1]) -32 else 24;
    return .{ .left = left, .top = top, .right = left + w, .bottom = top + 24 };
}

/// How far a point is from the arrow's outline, less than 0 inside.
fn arrowDistance(px: f32, py: f32) f32 {
    var near: f32 = std.math.floatMax(f32);
    var inside = false;
    var j = arrow.len - 1;
    for (arrow, 0..) |a, i| {
        const b = arrow[j];
        j = i;
        const ex = b[0] - a[0];
        const ey = b[1] - a[1];
        const wx = px - a[0];
        const wy = py - a[1];
        const k = std.math.clamp((wx * ex + wy * ey) / (ex * ex + ey * ey), 0, 1);
        const dx = wx - ex * k;
        const dy = wy - ey * k;
        near = @min(near, dx * dx + dy * dy);
        if ((a[1] > py) != (b[1] > py) and px < ex * (py - a[1]) / ey + a[0]) inside = !inside;
    }
    return if (inside) -@sqrt(near) else @sqrt(near);
}

fn pillDistance(px: f32, py: f32, a: Area) f32 {
    const r = (a.bottom - a.top) / 2;
    const cx = std.math.clamp(px, a.left + r, a.right - r);
    return std.math.hypot(px - cx, py - (a.top + r)) - r;
}

/// Puts a color over a pixel. Colors are stored with their alpha multiplied in.
fn over(p: *Pixel, color: [3]f32, alpha: f32) void {
    if (alpha <= 0) return;
    const keep = 1 - alpha;
    const mix = struct {
        fn mix(old: u8, new: f32, k: f32) u8 {
            return @intFromFloat(@round(std.math.clamp(@as(f32, @floatFromInt(old)) * k + new * 255, 0, 255)));
        }
    }.mix;
    p.* = .{ .r = mix(p.r, color[0] * alpha, keep), .g = mix(p.g, color[1] * alpha, keep), .b = mix(p.b, color[2] * alpha, keep), .a = mix(p.a, alpha, keep) };
}

const Picture = struct {
    pixels: []Pixel,
    w: usize,
    h: usize,
    area: Area,
    scale: f32,

    fn size(area: Area, scale: f32) [2]usize {
        return .{ @intFromFloat(@ceil((area.right - area.left) * scale)), @intFromFloat(@ceil((area.bottom - area.top) * scale)) };
    }

    /// `ripple` runs from 0 to 1 while a click spreads.
    fn draw(p: Picture, tag: ?Area, ripple: ?f32) void {
        @memset(p.pixels, .{});
        for (0..p.h) |iy| for (0..p.w) |ix| {
            const px = p.area.left + (@as(f32, @floatFromInt(ix)) + 0.5) / p.scale;
            const py = p.area.top + (@as(f32, @floatFromInt(iy)) + 0.5) / p.scale;
            const to = &p.pixels[iy * p.w + ix];
            if (ripple) |k| {
                const grown = easeOut(k);
                over(to, blue, p.cover(std.math.hypot(px, py) - 18 * (0.35 + 0.65 * grown)) * 0.4 * (1 - grown));
            }
            if (tag) |t| over(to, blue, p.cover(pillDistance(px, py, t)));
            const d = arrowDistance(px, py);
            over(to, white, p.cover(d - 6.5));
            over(to, blue, p.cover(d - 3.75));
        };
    }

    /// How much of a pixel a shape covers, for a smooth edge.
    fn cover(p: Picture, distance: f32) f32 {
        return std.math.clamp(0.5 - distance * p.scale, 0, 1);
    }
};

fn easeOut(k: f32) f32 {
    const left = 1 - std.math.clamp(k, 0, 1);
    return 1 - left * left * left;
}

/// Reads the screen's text size, `96` being normal.
fn scaleOf(dpi: []const u8) f32 {
    const v = std.fmt.parseFloat(f32, std.mem.trim(u8, dpi, " ")) catch return 1;
    if (!(v > 0)) return 1;
    return std.math.clamp(@round(v / 96 * 4) / 4, 1, 3);
}

const View = struct {
    d: *x11.Display,
    region: Region,
    pango: ?Pango,
    font: ?*anyopaque = null,
    root: x11.Id,
    window: x11.Id,
    gc: ?*anyopaque,
    visual: ?*anyopaque,
    scale: f32,
    screen: [2]f32,
    manager: x11.Id,

    pixels: []Pixel = &.{},
    label: [240]u8 = undefined,
    label_len: usize = 0,
    tag: ?Area = null,
    area: Area = small,

    shown: bool = false,
    covered: bool = false,
    at: [2]f64 = .{ 0, 0 },
    from: [2]f64 = .{ 0, 0 },
    to: [2]f64 = .{ 0, 0 },
    moving: ?i64 = null,
    ripple: ?i64 = null,
    last: i64 = 0,

    fn open() ?View {
        const x = &x11.x;
        const region = sys.load(Region, &.{ "libXfixes.so.3", "libXfixes.so" }) orelse return null;
        const d = x11.connect(1) orelse return null;
        const root = x.XDefaultRootWindow(d);
        const screen = x.XDefaultScreen(d);
        var a: c_int = 5;
        var b: c_int = 0;
        const Visual = extern struct { visual: ?*anyopaque, id: c_ulong, screen: c_int, depth: c_int, class: c_int, masks: [3]c_ulong, colors: c_int, bits: c_int };
        var info: Visual = undefined;
        if (region.XFixesQueryExtension(d, &a, &b) == 0 or x.XMatchVisualInfo(d, screen, 32, 4, &info) == 0) {
            _ = x.XCloseDisplay(d);
            return null;
        }
        a = 5;
        _ = region.XFixesQueryVersion(d, &a, &b);
        const Attributes = extern struct { background_pixmap: x11.Id = 0, background: c_ulong = 0, border_pixmap: x11.Id = 0, border: c_ulong = 0, bit_gravity: c_int = 0, win_gravity: c_int = 0, backing: c_int = 0, planes: c_ulong = 0, pixel: c_ulong = 0, save_under: c_int = 0, events: c_long = 0, not_events: c_long = 0, override: c_int = 0, colormap: x11.Id = 0, cursor: x11.Id = 0 };
        // Exposure is the only event it wants.
        var set: Attributes = .{ .events = 1 << 15, .override = 1, .colormap = x.XCreateColormap(d, root, info.visual, 0) };
        const mask = 1 << 1 | 1 << 3 | 1 << 9 | 1 << 11 | 1 << 13;
        const w = x.XCreateWindow(d, root, 0, 0, 1, 1, 0, 32, 1, info.visual, mask, &set);
        // This kind gets no shadow and no animation.
        const kind: c_ulong = x.XInternAtom(d, "_NET_WM_WINDOW_TYPE_DND", 0);
        _ = x.XChangeProperty(d, w, x.XInternAtom(d, "_NET_WM_WINDOW_TYPE", 0), 4, 32, 0, @ptrCast(&kind), 1);
        const pid: c_ulong = @intCast(c.getpid());
        _ = x.XChangeProperty(d, w, x.XInternAtom(d, "_NET_WM_PID", 0), 6, 32, 0, @ptrCast(&pid), 1);
        // The mouse goes through it.
        const nothing = region.XFixesCreateRegion(d, null, 0);
        region.XFixesSetWindowShapeRegion(d, w, 2, 0, 0, nothing);
        region.XFixesDestroyRegion(d, nothing);
        var name: [24]u8 = undefined;
        const dpi = x.XGetDefault(d, "Xft", "dpi");
        const scale = scaleOf(if (dpi) |s| std.mem.span(s) else "");
        return .{
            .d = d,
            .region = region,
            .pango = sys.load(Pango, &.{ "libpangocairo-1.0.so.0", "libpangocairo-1.0.so" }),
            .root = root,
            .window = w,
            .gc = x.XCreateGC(d, w, 0, null),
            .visual = info.visual,
            .scale = scale,
            .screen = .{ @floatFromInt(x.XDisplayWidth(d, screen)), @floatFromInt(x.XDisplayHeight(d, screen)) },
            .manager = x.XInternAtom(d, std.fmt.bufPrintSentinel(&name, "_NET_WM_CM_S{d}", .{screen}, 0) catch "_NET_WM_CM_S0", 0),
        };
    }

    fn layout(v: *View, cr: ?*anyopaque) ?*anyopaque {
        const p = v.pango orelse return null;
        if (v.font == null) {
            v.font = p.pango_font_description_from_string("Geist, Inter, Cantarell, Noto Sans, Sans Semi-Bold");
            p.pango_font_description_set_absolute_size(v.font, @round(12 * v.scale) * 1024);
        }
        const l = p.pango_cairo_create_layout(cr) orelse return null;
        p.pango_layout_set_font_description(l, v.font);
        p.pango_layout_set_single_paragraph_mode(l, 1);
        p.pango_layout_set_text(l, &v.label, @intCast(v.label_len));
        return l;
    }

    /// The label's width in normal pixels, up to 240.
    fn measure(v: *View) ?f32 {
        if (v.label_len == 0) return null;
        const p = v.pango orelse return null;
        var one: [4]u8 align(4) = @splat(0);
        const surface = p.cairo_image_surface_create_for_data(&one, 0, 1, 1, 4);
        defer p.cairo_surface_destroy(surface);
        const cr = p.cairo_create(surface);
        defer p.cairo_destroy(cr);
        const l = v.layout(cr) orelse return null;
        defer p.g_object_unref(l);
        var w: c_int = 0;
        var h: c_int = 0;
        p.pango_layout_get_pixel_size(l, &w, &h);
        if (w <= 0) return null;
        return @min(240, @ceil(@as(f32, @floatFromInt(w)) / v.scale) + 2);
    }

    fn write(v: *View, picture: Picture, tag: Area) void {
        const p = v.pango orelse return;
        const surface = p.cairo_image_surface_create_for_data(@ptrCast(picture.pixels.ptr), 0, @intCast(picture.w), @intCast(picture.h), @intCast(picture.w * 4));
        defer p.cairo_surface_destroy(surface);
        const cr = p.cairo_create(surface);
        defer p.cairo_destroy(cr);
        const l = v.layout(cr) orelse return;
        defer p.g_object_unref(l);
        p.pango_layout_set_ellipsize(l, 3);
        p.pango_layout_set_width(l, @intFromFloat((tag.right - tag.left - 22) * v.scale * 1024));
        var w: c_int = 0;
        var h: c_int = 0;
        p.pango_layout_get_pixel_size(l, &w, &h);
        const middle = (tag.top + tag.bottom) / 2 - picture.area.top;
        p.cairo_set_source_rgba(cr, 1, 1, 1, 1);
        p.cairo_move_to(cr, (tag.left + 11 - picture.area.left) * v.scale, @round(middle * v.scale - @as(f32, @floatFromInt(h)) / 2));
        p.pango_cairo_show_layout(cr, l);
        p.cairo_surface_flush(surface);
    }

    fn corner(v: *View) [2]c_int {
        return .{ @intFromFloat(@round(v.at[0] + v.area.left * v.scale)), @intFromFloat(@round(v.at[1] + v.area.top * v.scale)) };
    }

    fn place(v: *View) void {
        const size = Picture.size(v.area, v.scale);
        const at = v.corner();
        _ = x11.x.XMoveResizeWindow(v.d, v.window, at[0], at[1], @intCast(size[0]), @intCast(size[1]));
    }

    fn paint(v: *View) void {
        const x = &x11.x;
        const size = Picture.size(v.area, v.scale);
        const n = size[0] * size[1];
        if (v.pixels.len < n) {
            const more = std.heap.c_allocator.alloc(Pixel, n) catch return;
            std.heap.c_allocator.free(v.pixels);
            v.pixels = more;
        }
        const picture: Picture = .{ .pixels = v.pixels[0..n], .w = size[0], .h = size[1], .area = v.area, .scale = v.scale };
        const spread: ?f32 = if (v.ripple) |t| if (sys.now() >= t) @as(f32, @floatFromInt(sys.now() - t)) / ripple_ms else null else null;
        picture.draw(v.tag, spread);
        if (v.tag) |t| v.write(picture, t);
        // Without a compositor nothing is see-through, so the window takes the
        // pointer's shape instead.
        if (x.XGetSelectionOwner(v.d, v.manager) == 0) v.cut(picture) else v.region.XFixesSetWindowShapeRegion(v.d, v.window, 0, 0, 0, 0);
        const image = x.XCreateImage(v.d, v.visual, 32, 2, 0, @ptrCast(picture.pixels.ptr), @intCast(size[0]), @intCast(size[1]), 32, @intCast(size[0] * 4)) orelse return;
        // The pixels are written in this machine's order.
        image.byte_order = if (@import("builtin").cpu.arch.endian() == .little) 0 else 1;
        _ = x.XPutImage(v.d, v.window, v.gc, image, 0, 0, 0, 0, @intCast(size[0]), @intCast(size[1]));
        image.data = null;
        _ = x.XFree(image);
    }

    fn cut(v: *View, p: Picture) void {
        var list: std.ArrayList(Rectangle) = .empty;
        defer list.deinit(std.heap.c_allocator);
        for (0..p.h) |y| {
            var ix: usize = 0;
            while (ix < p.w) {
                const from = ix;
                while (ix < p.w and p.pixels[y * p.w + ix].a >= 128) ix += 1;
                if (ix > from) list.append(std.heap.c_allocator, .{ .x = @intCast(from), .y = @intCast(y), .w = @intCast(ix - from), .h = 1 }) catch return;
                ix += 1;
            }
        }
        const r = v.region.XFixesCreateRegion(v.d, list.items.ptr, @intCast(list.items.len));
        v.region.XFixesSetWindowShapeRegion(v.d, v.window, 0, 0, 0, r);
        v.region.XFixesDestroyRegion(v.d, r);
    }

    fn follow(v: *View, o: Order) void {
        const now = sys.now();
        v.last = now;
        if (!v.shown) {
            // It starts at the mouse.
            const mouse = x11.mouseOn(v.d, v.root) orelse [2]i32{ 0, 0 };
            v.at = .{ @floatFromInt(mouse[0]), @floatFromInt(mouse[1]) };
            v.to = v.at;
            v.moving = null;
        }
        if (o.placed) {
            v.to = .{ o.x, o.y };
            if (std.math.hypot(v.to[0] - v.at[0], v.to[1] - v.at[1]) > 24) {
                v.from = v.at;
                v.moving = now;
            } else {
                v.at = v.to;
                v.moving = null;
            }
        }
        const len = @min(o.len, o.label.len);
        @memcpy(v.label[0..len], o.label[0..len]);
        v.label_len = len;
        v.area = small;
        v.tag = null;
        if (v.measure()) |w| {
            const s = v.scale;
            v.tag = tagArea(w, .{ @floatCast(v.to[0] / s), @floatCast(v.to[1] / s) }, .{ v.screen[0] / s, v.screen[1] / s });
            v.area = small.with(v.tag.?);
        }
        // A click spreads when the pointer has arrived.
        v.ripple = if (!o.click) null else if (v.moving != null) now + glide_ms else now;
        v.shown = true;
        v.place();
        v.paint();
        if (!v.covered) _ = x11.x.XMapRaised(v.d, v.window);
        v.paint();
    }

    fn lower(v: *View) void {
        v.shown = false;
        v.moving = null;
        v.ripple = null;
        _ = x11.x.XUnmapWindow(v.d, v.window);
    }

    /// One frame. Returns how long to sleep after it, -1 for until asked.
    fn step(v: *View) c_int {
        if (!v.shown) return -1;
        const now = sys.now();
        if (v.moving) |t| {
            const k = @as(f32, @floatFromInt(now - t)) / glide_ms;
            const e: f64 = easeOut(k);
            v.at = if (k >= 1) v.to else .{ v.from[0] + (v.to[0] - v.from[0]) * e, v.from[1] + (v.to[1] - v.from[1]) * e };
            if (k >= 1) v.moving = null;
            v.place();
        }
        if (v.ripple) |t| if (now >= t) {
            if (now - t >= ripple_ms) v.ripple = null;
            v.paint();
        };
        if (v.moving != null or v.ripple != null) return 8;
        const left = v.last + idle_ms - now;
        if (left <= 0) {
            v.lower();
            return -1;
        }
        return @intCast(left);
    }
};

fn run() void {
    var view: ?View = View.open();
    while (true) {
        var wait: c_int = -1;
        if (view) |*v| {
            while (x11.x.XPending(v.d) > 0) {
                var e: x11.Event = undefined;
                _ = x11.x.XNextEvent(v.d, &e);
                if (@as(*c_int, @ptrCast(&e)).* == 12 and v.shown) v.paint(); // Expose
            }
            wait = v.step();
            // Drawing may have read events that nobody would wake us for.
            if (x11.x.XPending(v.d) > 0) wait = 0;
            // What is left of a lost connection cannot be closed safely.
            if (x11.gone.load(.acquire)) view = null;
        }
        var two = [_]c.pollfd{
            .{ .fd = orders[0], .events = 1, .revents = 0 },
            .{ .fd = if (view) |v| x11.x.XConnectionNumber(v.d) else -1, .events = 1, .revents = 0 },
        };
        _ = c.poll(&two, 2, if (view == null) -1 else wait);
        if (two[0].revents == 0) continue;
        var o: Order = undefined;
        if (c.read(orders[0], std.mem.asBytes(&o), @sizeOf(Order)) != @sizeOf(Order)) return;
        if (view) |*v| switch (o.kind) {
            .point => v.follow(o),
            .hide => v.lower(),
            .off => {
                v.covered = true;
                _ = x11.x.XUnmapWindow(v.d, v.window);
            },
            .on => {
                v.covered = false;
                if (v.shown) _ = x11.x.XMapRaised(v.d, v.window);
            },
        };
        if (o.kind == .off or o.kind == .on) {
            if (view) |v| _ = x11.x.XSync(v.d, 0);
            _ = c.write(answers[1], std.mem.asBytes(&o.number), 4);
        }
    }
}

const testing = std.testing;

fn sample(p: Picture, x: f32, y: f32) Pixel {
    const ix: usize = @intFromFloat((x - p.area.left) * p.scale);
    const iy: usize = @intFromFloat((y - p.area.top) * p.scale);
    return p.pixels[iy * p.w + ix];
}

test "the pointer is a blue arrow with a white edge" {
    for ([_]f32{ 1, 1.5, 2 }) |scale| {
        const tag: Area = .{ .left = 26, .top = 24, .right = 100, .bottom = 48 };
        const area = small.with(tag);
        const size = Picture.size(area, scale);
        const p: Picture = .{ .pixels = try testing.allocator.alloc(Pixel, size[0] * size[1]), .w = size[0], .h = size[1], .area = area, .scale = scale };
        defer testing.allocator.free(p.pixels);
        p.draw(tag, null);
        const strong: Pixel = .{ .r = 46, .g = 122, .b = 255, .a = 255 };
        try testing.expectEqual(strong, sample(p, 11, 11));
        try testing.expectEqual(strong, sample(p, 60, 36));
        try testing.expectEqual(Pixel{ .r = 255, .g = 255, .b = 255, .a = 255 }, sample(p, 0.6, 5));
        try testing.expectEqual(Pixel{}, sample(p, -10, -10));
        // The label's corners are round.
        try testing.expectEqual(Pixel{}, sample(p, 99, 47));
        p.draw(null, 0);
        try testing.expect(sample(p, -3, 0).a > 0);
        try testing.expectEqual(Pixel{}, sample(p, -12, -12));
        // Nothing is cut off at the sides.
        p.draw(tag, 0.9);
        for (0..p.h) |y| try testing.expectEqual(0, p.pixels[y * p.w].a);
    }
}

test "the label stays on the screen" {
    const screen = [2]f32{ 1000, 800 };
    try testing.expectEqual(Area{ .left = 26, .top = 24, .right = 148, .bottom = 48 }, tagArea(100, .{ 10, 10 }, screen));
    const corner = tagArea(100, .{ 990, 790 }, screen);
    try testing.expect(corner.right <= 0 and corner.bottom <= 0);
}

test "the screen's scale" {
    try testing.expectEqual(1, scaleOf(""));
    try testing.expectEqual(1, scaleOf("96"));
    try testing.expectEqual(2, scaleOf(" 192"));
    try testing.expectEqual(1.25, scaleOf("120"));
    try testing.expectEqual(3, scaleOf("9999"));
    try testing.expectEqual(1, scaleOf("nan"));
}

test "a glide ends where it should" {
    try testing.expectEqual(0, easeOut(0));
    try testing.expectEqual(1, easeOut(1));
    try testing.expectEqual(1, easeOut(7));
    try testing.expect(easeOut(0.5) > 0.8);
}
