//! Vouy's own pointer on Windows: a window the size of the pointer, which lets
//! clicks through and is not in pictures of the screen. It has a thread of its
//! own that sleeps while the pointer is still.

const std = @import("std");
const api = @import("windows_api.zig");
const shape = @import("windows_shape.zig");

const wm_wake = 0x8001;
const wm_capturing = 0x8002;
/// It goes away by itself when nothing happens for this long.
const linger_ms = 11_000;

const Wish = struct {
    changed: bool = false,
    shown: bool = false,
    at: ?api.POINT = null,
    click: bool = false,
    text: [120]u16 = undefined,
    len: usize = 0,
};

var lock: api.Lock = .{};
var wish: Wish = .{};
var window: ?api.HWND = null;
var ready: ?api.HANDLE = null;
/// Windows before 10 version 2004 cannot leave a window out of pictures.
var left_out = false;

/// Moves the pointer there. Without a place it stays, or starts at the mouse.
pub fn show(at: ?api.POINT, text: []const u16, click: bool) bool {
    if (!start()) return false;
    {
        lock.take();
        defer lock.give();
        wish.changed = true;
        wish.shown = true;
        if (at) |p| wish.at = p;
        wish.click = wish.click or click;
        wish.len = @min(text.len, wish.text.len);
        @memcpy(wish.text[0..wish.len], text[0..wish.len]);
    }
    return api.PostMessageW(window.?, wm_wake, 0, 0) != 0;
}

pub fn hide() void {
    const w = window orelse return;
    {
        lock.take();
        defer lock.give();
        wish = .{ .changed = true };
    }
    _ = api.PostMessageW(w, wm_wake, 0, 0);
}

/// Returns once the pointer is off the screen, or back on it.
pub fn capturing(on: bool) void {
    const w = window orelse return;
    if (left_out) return;
    const abort_if_hung = 2;
    _ = api.SendMessageTimeoutW(w, wm_capturing, @intFromBool(on), 0, abort_if_hung, 500, null);
    if (on) _ = api.DwmFlush();
}

pub fn isOurs(w: api.HWND) bool {
    return window == w;
}

fn start() bool {
    if (window != null) return true;
    const event = ready orelse api.CreateEventW(null, 0, 0, null) orelse return false;
    ready = event;
    const thread = api.CreateThread(null, 1 << 20, body, null, 0x10000, null) orelse return false;
    _ = api.CloseHandle(thread);
    _ = api.WaitForSingleObject(event, api.infinite);
    return window != null;
}

// Everything below runs on the pointer's thread.

var me: Pointer = undefined;

fn body(_: ?*anyopaque) callconv(.winapi) u32 {
    _ = api.realPixels();
    const w = create();
    if (w) |made| {
        // WDA_EXCLUDEFROMCAPTURE
        left_out = api.SetWindowDisplayAffinity(made, 0x11) != 0;
        me = .{ .w = made };
    }
    window = w;
    _ = api.SetEvent(ready.?);
    if (w == null) return 0;
    while (true) {
        var msg: api.MSG = undefined;
        while (api.PeekMessageW(&msg, null, 0, 0, 1) != 0) _ = api.DispatchMessageW(&msg);
        const wait = me.step();
        if (wait == 0) {
            // The next frame starts when this one is on the screen.
            if (api.DwmFlush() < 0) api.Sleep(8);
            continue;
        }
        const any_input = 0x1CFF;
        _ = api.MsgWaitForMultipleObjectsEx(0, null, wait, any_input, 4);
    }
}

fn create() ?api.HWND {
    const instance = api.GetModuleHandleW(null);
    const name = api.wide("VouyPointer");
    _ = api.RegisterClassExW(&.{ .proc = onMessage, .instance = instance, .name = name });
    const layered = 0x80000;
    const through = 0x20;
    const no_taskbar = 0x80;
    const never_active = 0x08000000;
    const topmost = 0x8;
    const popup = 0x80000000;
    return api.CreateWindowExW(layered | through | no_taskbar | never_active | topmost, name, api.wide(""), popup, 0, 0, 1, 1, null, null, instance, null);
}

fn onMessage(w: api.HWND, msg: u32, wp: usize, lp: isize) callconv(.winapi) isize {
    switch (msg) {
        wm_wake => return 0,
        wm_capturing => {
            if (me.shown) _ = api.ShowWindow(w, if (wp != 0) 0 else 4);
            return 0;
        },
        // Clicks go through.
        0x0084 => return -1,
        // The next step draws it for its new screen.
        0x02E0 => return 0,
        else => return api.DefWindowProcW(w, msg, wp, lp),
    }
}

/// A picture Windows and we can both draw in.
const Canvas = struct {
    dc: api.HDC,
    bitmap: api.HANDLE,
    before: ?api.HANDLE,
    pixels: []u32,
    size: api.POINT,

    fn init(w: i32, h: i32) ?Canvas {
        const dc = api.CreateCompatibleDC(null) orelse return null;
        var bits: ?[*]u32 = null;
        const bitmap = api.CreateDIBSection(null, &.{ .width = w, .height = -h }, 0, &bits, null, 0) orelse {
            _ = api.DeleteDC(dc);
            return null;
        };
        const n: usize = @intCast(w * h);
        return .{ .dc = dc, .bitmap = bitmap, .before = api.SelectObject(dc, bitmap), .pixels = bits.?[0..n], .size = .{ .x = w, .y = h } };
    }

    fn deinit(c: Canvas) void {
        if (c.before) |b| _ = api.SelectObject(c.dc, b);
        _ = api.DeleteObject(c.bitmap);
        _ = api.DeleteDC(c.dc);
    }
};

const Pointer = struct {
    w: api.HWND,
    shown: bool = false,
    tip: api.POINT = .{ .x = 0, .y = 0 },
    from: api.POINT = .{ .x = 0, .y = 0 },
    to: api.POINT = .{ .x = 0, .y = 0 },
    moving: bool = false,
    left_at: i64 = 0,
    /// When the ring of a click starts.
    ring_at: ?i64 = null,
    touched: i64 = 0,
    look: shape.Look = .{ .scale = 1 },
    text: [120]u16 = undefined,
    len: usize = 0,
    canvas: ?Canvas = null,
    /// How much of each pixel the letters cover, for `look`.
    letters: []u8 = &.{},

    /// Does what is due. Returns how long to sleep, 0 while something moves.
    fn step(p: *Pointer) u32 {
        const now = clock();
        if (take()) |new| {
            if (!new.shown) {
                p.vanish();
            } else p.begin(new, now);
        }
        if (!p.shown) return api.infinite;
        if (now - p.touched > linger_ms) {
            p.vanish();
            return api.infinite;
        }
        var busy = false;
        if (p.moving) {
            const ms: f32 = @floatFromInt(now - p.left_at);
            p.tip = .{ .x = shape.between(p.from.x, p.to.x, ms), .y = shape.between(p.from.y, p.to.y, ms) };
            p.moving = ms < shape.glide_ms;
            busy = p.moving;
            p.place();
        }
        if (p.ring_at) |at| if (now >= at) {
            const k = @as(f32, @floatFromInt(now - at)) / shape.ripple_ms;
            if (k >= 1) p.ring_at = null else busy = true;
            p.draw(if (k >= 1) null else k);
        } else {
            busy = true;
        };
        return if (busy) 0 else @intCast(@max(1, linger_ms - (now - p.touched) + 1));
    }

    fn begin(p: *Pointer, new: Wish, now: i64) void {
        const first = !p.shown;
        if (first) {
            _ = api.GetCursorPos(&p.tip);
            p.to = p.tip;
        }
        p.touched = now;
        if (new.at) |at| p.to = at;
        const screen = Screen.at(p.to);
        const still = !animations();
        const far = std.math.hypot(@as(f32, @floatFromInt(p.to.x - p.tip.x)), @as(f32, @floatFromInt(p.to.y - p.tip.y)));
        p.moving = !still and far > 24 * screen.scale;
        p.from = p.tip;
        p.left_at = now;
        if (!p.moving) p.tip = p.to;
        p.ring_at = if (new.click and !still) (if (p.moving) now + shape.glide_ms else now) else null;
        if (first or p.look.scale != screen.scale or !std.mem.eql(u16, p.text[0..p.len], new.text[0..new.len])) {
            p.len = new.len;
            @memcpy(p.text[0..p.len], new.text[0..new.len]);
            p.look = .{ .scale = screen.scale };
            p.write();
        }
        // The pill goes where there is room at the end of the way.
        p.look.left = false;
        p.look.above = false;
        if (p.look.pill()) |pill| {
            p.look.left = p.to.x + pill.r > screen.area.right;
            p.look.above = p.to.y + pill.b > screen.area.bottom;
        }
        p.draw(null);
        if (first and p.canvas != null) {
            _ = api.ShowWindow(p.w, 4);
            p.shown = true;
        }
        p.place();
    }

    fn vanish(p: *Pointer) void {
        _ = api.ShowWindow(p.w, 0);
        p.shown = false;
        p.moving = false;
        p.ring_at = null;
        if (p.canvas) |c| c.deinit();
        p.canvas = null;
    }

    fn corner(p: *const Pointer) api.POINT {
        const box = p.look.box();
        return .{ .x = p.tip.x + box.l, .y = p.tip.y + box.t };
    }

    /// Moves the picture without drawing it again.
    fn place(p: *Pointer) void {
        const at = p.corner();
        const only_place = 0x0001 | 0x0010 | 0x0200;
        const top = -1;
        _ = api.SetWindowPos(p.w, top, at.x, at.y, 0, 0, only_place);
    }

    fn draw(p: *Pointer, ripple: ?f32) void {
        const box = p.look.box();
        if (p.canvas) |c| if (c.size.x != box.width() or c.size.y != box.height()) {
            c.deinit();
            p.canvas = null;
        };
        if (p.canvas == null) p.canvas = Canvas.init(box.width(), box.height());
        const c = p.canvas orelse return;
        _ = api.GdiFlush();
        shape.paint(c.pixels, p.look, ripple, p.letters);
        const at = p.corner();
        _ = api.UpdateLayeredWindow(p.w, null, &at, &c.size, c.dc, &.{ .x = 0, .y = 0 }, 0, &.{}, 2);
    }

    /// Lets Windows draw the words, in every script, and keeps their coverage.
    fn write(p: *Pointer) void {
        std.heap.c_allocator.free(p.letters);
        p.letters = &.{};
        p.look.words = 0;
        if (p.len == 0) return;
        const s = p.look.scale;
        const w = shape.px(shape.longest_words * s);
        const h = (shape.Look{ .scale = s, .words = 1 }).pill().?.height();
        const c = Canvas.init(w, h) orelse return;
        defer c.deinit();
        const smooth = 4;
        const semibold = 600;
        const font = api.CreateFontW(-@as(i32, @intFromFloat(@round(12 * s))), 0, 0, 0, semibold, 0, 0, 0, 1, 0, 0, smooth, 0, api.wide("Segoe UI")) orelse return;
        defer _ = api.DeleteObject(font);
        const old = api.SelectObject(c.dc, font);
        defer if (old) |o| {
            _ = api.SelectObject(c.dc, o);
        };
        _ = api.SetTextColor(c.dc, 0xFFFFFF);
        _ = api.SetBkMode(c.dc, 1);
        const one_line = 0x20 | 0x800;
        const measure = 0x400;
        const centered_with_dots = 0x4 | 0x8000;
        const from_right: u32 = if (rightToLeft(p.text[0..p.len])) 0x20000 else 0;
        var r: api.RECT = .{ .left = 0, .top = 0, .right = w, .bottom = h };
        if (api.DrawTextW(c.dc, &p.text, @intCast(p.len), &r, one_line | measure | from_right) == 0) return;
        const words = std.math.clamp(r.right - r.left, 1, w);
        r = .{ .left = 0, .top = 0, .right = words, .bottom = h };
        @memset(c.pixels, 0);
        _ = api.DrawTextW(c.dc, &p.text, @intCast(p.len), &r, one_line | centered_with_dots | from_right);
        _ = api.GdiFlush();
        const letters = std.heap.c_allocator.alloc(u8, @intCast(words * h)) catch return;
        const row: usize = @intCast(words);
        for (0..@intCast(h)) |y| {
            const line = c.pixels[y * @as(usize, @intCast(w)) ..][0..row];
            for (line, letters[y * row ..][0..row]) |pixel, *cover| cover.* = @truncate(pixel >> 8);
        }
        p.letters = letters;
        p.look.words = words;
    }
};

fn take() ?Wish {
    lock.take();
    defer lock.give();
    if (!wish.changed) return null;
    const now = wish;
    wish.changed = false;
    wish.click = false;
    wish.at = null;
    return now;
}

const Screen = struct {
    scale: f32 = 1,
    area: api.RECT = .{ .left = 0, .top = 0, .right = std.math.maxInt(i32), .bottom = std.math.maxInt(i32) },

    fn at(p: api.POINT) Screen {
        var out: Screen = .{};
        const nearest = 2;
        const monitor = api.MonitorFromPoint(p, nearest) orelse return out;
        var dpi: [2]u32 = .{ 96, 96 };
        if (api.GetDpiForMonitor(monitor, 0, &dpi[0], &dpi[1]) >= 0) out.scale = @as(f32, @floatFromInt(std.math.clamp(dpi[0], 48, 960))) / 96;
        var info: api.MONITORINFO = .{};
        if (api.GetMonitorInfoW(monitor, &info) != 0) out.area = info.monitor;
        return out;
    }
};

fn rightToLeft(text: []const u16) bool {
    for (text) |u| switch (u) {
        0x0590...0x08FF, 0xFB1D...0xFDFF, 0xFE70...0xFEFC => return true,
        'A'...'Z', 'a'...'z', 0x00C0...0x058F, 0x0900...0x1FFF, 0x3040...0xD7FF => return false,
        else => {},
    };
    return false;
}

/// The "Animation effects" switch in Settings, under Accessibility.
fn animations() bool {
    var on: api.BOOL = 1;
    const client_area_animation = 0x1042;
    return api.SystemParametersInfoW(client_area_animation, 0, &on, 0) == 0 or on != 0;
}

fn clock() i64 {
    var now: i64 = 0;
    var per_second: i64 = 1;
    _ = api.QueryPerformanceCounter(&now);
    _ = api.QueryPerformanceFrequency(&per_second);
    return @divTrunc(now, @max(1, @divTrunc(per_second, 1000)));
}
