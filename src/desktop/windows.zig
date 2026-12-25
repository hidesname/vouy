//! Computer control on Windows, through Win32 and UI Automation. Runs in Vouy's
//! own process, so nothing has to start first.

const std = @import("std");
const desktop = @import("desktop.zig");
const api = @import("windows_api.zig");
const input = @import("windows_input.zig");
const uia = @import("windows_uia.zig");
const pointer = @import("windows_pointer.zig");
const shell = @import("windows_shell.zig");

const Failure = desktop.Failure;
const Request = desktop.Request;
const Answer = desktop.Answer;

/// What a scene holds at most.
const most = 220;

const Action = enum { scene, screen, mouse, has_app, open_app, open_url, click, double_click, right_click, middle_click, move, drag, scroll, type, key, list_windows, focus_window, pointer, hide_overlay, capturing };

pub fn call(arena: std.mem.Allocator, req: Request, json: *Answer) Failure!void {
    const before = api.realPixels();
    defer _ = api.SetThreadDpiAwarenessContext(before);
    const action = std.meta.stringToEnum(Action, req.action) orelse return error.Unsupported;
    switch (action) {
        .scene => try scene(arena, req, json),
        .screen => {
            // The primary screen always starts at 0, 0.
            try put(json, "x", 0);
            try put(json, "y", 0);
            try put(json, "w", api.GetSystemMetrics(0));
            try put(json, "h", api.GetSystemMetrics(1));
        },
        .mouse => {
            var at: api.POINT = undefined;
            if (api.GetCursorPos(&at) == 0) return error.Refused;
            try put(json, "x", at.x);
            try put(json, "y", at.y);
        },
        .has_app => try shell.find(try wideTrimmed(arena, req.app)),
        .open_app => {
            const name = try wideTrimmed(arena, req.app);
            try put(json, "opened", try input.utf8(arena, try shell.openApp(name)));
        },
        .open_url => {
            const url = std.mem.trim(u8, req.url, " \r\n\t");
            if (!desktop.webAddress(url)) return error.BadRequest;
            try shell.openAddress(try wide(arena, url));
            try put(json, "opened", url);
        },
        .click => try click(req, .left, 1, json),
        .double_click => try click(req, .left, 2, json),
        .right_click => try click(req, .right, 1, json),
        .middle_click => try click(req, .middle, 1, json),
        .move => {
            const area = allScreens();
            const to = try spot(req.x, req.y, area);
            try send(&.{input.move(to, area)});
            try put(json, "x", to.x);
            try put(json, "y", to.y);
        },
        .drag => try drag(req),
        .scroll => try scroll(req),
        .type => try typeText(req.text),
        .key => try pressKeys(if (req.combo.len > 0) req.combo else req.text),
        .list_windows => {
            try json.objectField("windows");
            try json.beginArray();
            const front = api.GetForegroundWindow();
            for (try windows(arena)) |w| {
                try json.beginObject();
                try put(json, "app", try input.utf8(arena, w.app));
                try put(json, "title", try input.utf8(arena, w.title));
                try put(json, "active", w.handle == front);
                try put(json, "x", w.rect.left);
                try put(json, "y", w.rect.top);
                try put(json, "w", w.rect.right -| w.rect.left);
                try put(json, "h", w.rect.bottom -| w.rect.top);
                try json.endObject();
            }
            try json.endArray();
        },
        .focus_window => try focusWindow(arena, req, json),
        .pointer => {
            const at: ?api.POINT = if (req.x != null and req.y != null) at: {
                const p = try spot(req.x, req.y, allScreens());
                break :at .{ .x = p.x, .y = p.y };
            } else null;
            if (!pointer.show(at, try wide(arena, req.text), std.mem.eql(u8, req.window_op, "click"))) return error.Refused;
        },
        .hide_overlay => pointer.hide(),
        .capturing => pointer.capturing(std.mem.eql(u8, req.window_op, "on")),
    }
}

fn put(json: *Answer, name: []const u8, value: anytype) Failure!void {
    try json.objectField(name);
    try json.write(value);
}

fn wide(arena: std.mem.Allocator, text: []const u8) Failure![:0]const u16 {
    return std.unicode.utf8ToUtf16LeAllocZ(arena, text) catch |e| switch (e) {
        error.OutOfMemory => error.OutOfMemory,
        error.InvalidUtf8 => error.BadRequest,
    };
}

fn wideTrimmed(arena: std.mem.Allocator, text: []const u8) Failure![]const u16 {
    const name = input.trim(try wide(arena, text));
    return if (name.len == 0) error.BadRequest else name;
}

// Windows

const Window = struct { handle: api.HWND, app: []const u16, title: []const u16, rect: api.RECT };

const Listing = struct { arena: std.mem.Allocator, list: std.ArrayList(Window) = .empty, failed: bool = false };

/// The windows a person sees, the front one first.
fn windows(arena: std.mem.Allocator) Failure![]const Window {
    var all: Listing = .{ .arena = arena };
    _ = api.EnumWindows(each, @bitCast(@intFromPtr(&all)));
    return if (all.failed) error.OutOfMemory else all.list.items;
}

fn each(w: api.HWND, arg: isize) callconv(.winapi) api.BOOL {
    const all: *Listing = @ptrFromInt(@as(usize, @bitCast(arg)));
    if (api.IsWindowVisible(w) == 0 or cloaked(w)) return 1;
    var rect: api.RECT = undefined;
    if (api.GetWindowRect(w, &rect) == 0 or rect.right -| rect.left < 40 or rect.bottom -| rect.top < 30) return 1;
    // This one does not ask the window, which may hang.
    var buf: [512]u16 = undefined;
    const len = api.InternalGetWindowText(w, &buf, buf.len);
    const title = input.trim(buf[0..@intCast(@max(len, 0))]);
    if (title.len == 0) return 1;
    keep(all, w, title, rect) catch {
        all.failed = true;
        return 0;
    };
    return 1;
}

fn keep(all: *Listing, w: api.HWND, title: []const u16, rect: api.RECT) error{OutOfMemory}!void {
    var buf: [1024]u16 = undefined;
    try all.list.append(all.arena, .{
        .handle = w,
        .app = try all.arena.dupe(u16, appOf(w, &buf)),
        .title = try all.arena.dupe(u16, title),
        .rect = rect,
    });
}

/// On another desktop, or an app Windows keeps asleep.
fn cloaked(w: api.HWND) bool {
    var state: u32 = 0;
    const attribute = 14;
    return api.DwmGetWindowAttribute(w, attribute, &state, @sizeOf(u32)) >= 0 and state != 0;
}

/// The name of the program file, without its ending.
fn appOf(w: api.HWND, buf: *[1024]u16) []const u16 {
    var pid: u32 = 0;
    _ = api.GetWindowThreadProcessId(w, &pid);
    const process = api.OpenProcess(query_limited, 0, pid) orelse return &.{};
    defer _ = api.CloseHandle(process);
    var len: u32 = buf.len;
    if (api.QueryFullProcessImageNameW(process, 0, buf, &len) == 0) return &.{};
    const path = buf[0..len];
    const name = if (std.mem.lastIndexOfScalar(u16, path, '\\')) |i| path[i + 1 ..] else path;
    const dot = std.mem.lastIndexOfScalar(u16, name, '.') orelse name.len;
    return name[0..dot];
}

const query_limited = 0x1000;

fn isVouy(w: api.HWND) bool {
    var pid: u32 = 0;
    _ = api.GetWindowThreadProcessId(w, &pid);
    if (pid == api.GetCurrentProcessId()) return true;
    var buf: [1024]u16 = undefined;
    return shell.startsWith(appOf(w, &buf), api.wide("vouy"));
}

/// The window to work in: the one in front, or the first controllable one behind Vouy.
fn target(arena: std.mem.Allocator) Failure!?api.HWND {
    if (api.GetForegroundWindow()) |front| if (!isVouy(front) and allowedOk(front)) return front;
    for (try windows(arena)) |w| {
        if (isVouy(w.handle) or api.IsIconic(w.handle) != 0) continue;
        if (shell.startsWith(w.app, api.wide("explorer")) and shell.startsWith(w.title, api.wide("Program Manager"))) continue;
        if (allowedOk(w.handle)) return w.handle;
    }
    for (try windows(arena)) |w| if (!isVouy(w.handle) and api.IsIconic(w.handle) == 0) return w.handle;
    return null;
}

fn allowedOk(w: api.HWND) bool {
    allowed(w) catch return false;
    return true;
}

/// Keys and clicks must land in that window, not in Vouy. Returns it in front.
fn makeReady() Failure!api.HWND {
    if (api.GetForegroundWindow()) |front| if (!isVouy(front)) {
        try allowed(front);
        return front;
    };
    var memory: std.heap.ArenaAllocator = .init(std.heap.c_allocator);
    defer memory.deinit();
    const to = try target(memory.allocator()) orelse return error.Refused;
    try allowed(to);
    return if (bringForward(to)) to else error.Refused;
}

fn bringForward(w: api.HWND) bool {
    const restore = 9;
    if (api.IsIconic(w) != 0) _ = api.ShowWindowAsync(w, restore);
    if (api.SetForegroundWindow(w) != 0 and inFront(w, 10)) return true;
    // Windows lets a program change the front window only right after input.
    send(&.{input.press(input.vk_alt, false)}) catch return false;
    _ = api.SetForegroundWindow(w);
    send(&.{input.press(input.vk_alt, true)}) catch {};
    return inFront(w, 20);
}

fn inFront(w: api.HWND, tries: usize) bool {
    for (0..tries) |_| {
        if (api.GetForegroundWindow() == w) return true;
        api.Sleep(15);
    }
    return false;
}

/// Windows drops input for programs with more rights and does not say so.
fn allowed(w: api.HWND) Failure!void {
    var pid: u32 = 0;
    _ = api.GetWindowThreadProcessId(w, &pid);
    if (pid == 0) return;
    const own = rights(api.GetCurrentProcess()) orelse return;
    const high = 0x3000;
    if (own >= high) return;
    const process = api.OpenProcess(query_limited, 0, pid) orelse return error.Refused;
    defer _ = api.CloseHandle(process);
    // Only refuse when the target is confirmed to run at a higher integrity level.
    // Sandboxed UWP apps may deny token queries even though Medium-integrity input works.
    if (rights(process)) |other| {
        if (other > own) return error.Refused;
    }
}

/// The integrity level of a process.
fn rights(process: api.HANDLE) ?u32 {
    var token: api.HANDLE = undefined;
    const query = 8;
    if (api.OpenProcessToken(process, query, &token) == 0) return null;
    defer _ = api.CloseHandle(token);
    const Label = extern struct { sid: *anyopaque, attributes: u32, room: [80]u8 };
    var label: Label = undefined;
    var used: u32 = 0;
    const integrity_level = 25;
    if (api.GetTokenInformation(token, integrity_level, &label, @sizeOf(Label), &used) == 0) return null;
    const count = api.GetSidSubAuthorityCount(label.sid).*;
    return if (count == 0) null else api.GetSidSubAuthority(label.sid, count - 1).*;
}

fn focusWindow(arena: std.mem.Allocator, req: Request, json: *Answer) Failure!void {
    const app = input.trim(try wide(arena, req.app));
    const title = input.trim(try wide(arena, req.title));
    if (app.len == 0 and title.len == 0) return error.BadRequest;
    const Op = enum { focus, minimize, maximize, close };
    const op = std.meta.stringToEnum(Op, req.window_op) orelse return error.BadRequest;
    const hit = for (try windows(arena)) |w| {
        const by_app = app.len == 0 or shell.contains(w.app, app) or shell.contains(w.title, app);
        if (by_app and (title.len == 0 or shell.contains(w.title, title))) break w;
    } else return error.NotFound;
    const done = switch (op) {
        .focus => bringForward(hit.handle),
        .minimize => api.ShowWindowAsync(hit.handle, 6) != 0,
        .maximize => api.ShowWindowAsync(hit.handle, 3) != 0,
        .close => api.PostMessageW(hit.handle, 0x0010, 0, 0) != 0,
    };
    if (!done) return error.Refused;
    try put(json, "app", try input.utf8(arena, hit.app));
    try put(json, "title", try input.utf8(arena, hit.title));
}

fn scene(arena: std.mem.Allocator, req: Request, json: *Answer) Failure!void {
    const w = try target(arena);
    var title: [512]u16 = undefined;
    var app: [1024]u16 = undefined;
    const len: usize = if (w) |h| @intCast(@max(0, api.InternalGetWindowText(h, &title, title.len))) else 0;
    try put(json, "app", if (w) |h| try input.utf8(arena, appOf(h, &app)) else "");
    try put(json, "title", try input.utf8(arena, input.trim(title[0..len])));
    // A window that does not answer has no controls to offer.
    const items = if (w) |h| uia.read(h, std.math.clamp(req.max_items, 1, most)) orelse &.{} else &.{};
    try json.objectField("elements");
    try json.beginArray();
    for (items) |item| {
        try json.beginObject();
        try put(json, "role", @tagName(item.role));
        try put(json, "name", item.name);
        try put(json, "value", item.value);
        try put(json, "focused", item.focused);
        try put(json, "cx", item.cx);
        try put(json, "cy", item.cy);
        try put(json, "handle", item.handle);
        try json.endObject();
    }
    try json.endArray();
}

// Mouse and keys

/// Sends everything at once, so nothing gets in between. When Windows takes
/// only a part, what that part holds down is let go.
fn send(inputs: []const input.Input) Failure!void {
    if (inputs.len == 0) return;
    const taken = api.SendInput(@intCast(inputs.len), inputs.ptr, @sizeOf(input.Input));
    if (taken == inputs.len) return;
    var buf: [8]input.Input = undefined;
    const back = input.release(inputs[0..@min(taken, inputs.len)], &buf);
    if (back.len > 0) _ = api.SendInput(@intCast(back.len), back.ptr, @sizeOf(input.Input));
    return error.Refused;
}

fn allScreens() input.Area {
    return .{ .x = api.GetSystemMetrics(76), .y = api.GetSystemMetrics(77), .w = api.GetSystemMetrics(78), .h = api.GetSystemMetrics(79) };
}

fn spot(x: ?f64, y: ?f64, area: input.Area) Failure!input.Spot {
    return input.spot(x orelse return error.BadRequest, y orelse return error.BadRequest, area) orelse error.BadRequest;
}

fn main(which: input.Button) input.Button {
    const swap_button = 23;
    return input.swapped(which, api.GetSystemMetrics(swap_button) != 0);
}

/// Vouy never presses its own buttons, such as the ones that ask permission.
fn notVouy(at: input.Spot) Failure!void {
    const under = api.WindowFromPoint(.{ .x = at.x, .y = at.y }) orelse return;
    const root = 2;
    const w = api.GetAncestor(under, root) orelse under;
    if (pointer.isOurs(w)) return;
    if (isVouy(w)) return error.Refused;
    try allowed(w);
}

fn click(req: Request, which: input.Button, times: usize, json: *Answer) Failure!void {
    const area = allScreens();
    const to = try spot(req.x, req.y, area);
    const pressed = which == .left and times == 1 and if (req.handle) |h| blk: {
        _ = makeReady() catch {};
        break :blk uia.press(h);
    } else false;
    if (!pressed) {
        try notVouy(to);
        letGo();
        var buf: [5]input.Input = undefined;
        try send(input.click(to, area, main(which), times, &buf));
    }
    try put(json, "x", to.x);
    try put(json, "y", to.y);
}

fn drag(req: Request) Failure!void {
    const area = allScreens();
    const from = try spot(req.x, req.y, area);
    const to = try spot(req.to_x, req.to_y, area);
    _ = try makeReady();
    try notVouy(from);
    letGo();
    const left = main(.left);
    try send(&.{ input.move(from, area), input.down(left) });
    // Programs start a drag only when they see the mouse move.
    const steps = 16;
    for (1..steps + 1) |i| {
        api.Sleep(8);
        const k = @as(f64, @floatFromInt(i)) / steps;
        const at: input.Spot = .{ .x = part(from.x, to.x, k), .y = part(from.y, to.y, k) };
        send(&.{input.move(at, area)}) catch |e| {
            send(&.{input.up(left)}) catch {};
            return e;
        };
    }
    api.Sleep(30);
    send(&.{ input.move(to, area), input.up(left) }) catch |e| {
        send(&.{input.up(left)}) catch {};
        return e;
    };
}

fn part(from: i32, to: i32, k: f64) i32 {
    const a: f64 = @floatFromInt(from);
    return @intFromFloat(@round(a + (@as(f64, @floatFromInt(to)) - a) * k));
}

fn scroll(req: Request) Failure!void {
    const area = allScreens();
    const front = try makeReady();
    const to = if (req.x != null or req.y != null) try spot(req.x, req.y, area) else try over(front, area);
    try notVouy(to);
    var buf: [201]input.Input = undefined;
    buf[0] = input.move(to, area);
    // A page is the least that makes sense when nothing says how far.
    const dy: f64 = if (req.dy == 0 and req.dx == 0) -360 else req.dy;
    var n = 1 + input.wheel(dy, false, buf[1..101]).len;
    n += input.wheel(req.dx, true, buf[n..][0..100]).len;
    try send(buf[0..n]);
}

/// The wheel turns what is under the mouse: where it is, or the middle of `w`.
fn over(w: api.HWND, area: input.Area) Failure!input.Spot {
    var r: api.RECT = undefined;
    var at: api.POINT = undefined;
    if (api.GetWindowRect(w, &r) == 0) return error.Refused;
    if (api.GetCursorPos(&at) != 0 and at.x >= r.left and at.x < r.right and at.y >= r.top and at.y < r.bottom) {
        const here: input.Spot = .{ .x = at.x, .y = at.y };
        if (notVouy(here)) |_| return here else |_| {}
    }
    const x = @divTrunc(@as(i64, r.left) + r.right, 2);
    const y = @divTrunc(@as(i64, r.top) + r.bottom, 2);
    return spot(@floatFromInt(x), @floatFromInt(y), area);
}

/// Waits until the person let go of Ctrl, Shift, Alt and the Windows key, for
/// example of the shortcut that called Vouy. They would turn text into commands.
fn letGo() void {
    const keys = [_]u16{ 0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5, 0x5B, 0x5C };
    for (0..25) |_| {
        for (keys) |vk| {
            if (api.GetAsyncKeyState(vk) < 0) break;
        } else return;
        api.Sleep(10);
    }
    // A key without a meaning in between keeps Alt from opening a menu.
    var buf: [keys.len + 2]input.Input = undefined;
    buf[0] = input.press(0xE8, false);
    buf[1] = input.press(0xE8, true);
    var n: usize = 2;
    for (keys) |vk| if (api.GetAsyncKeyState(vk) < 0) {
        buf[n] = input.press(vk, true);
        n += 1;
    };
    if (n > 2) send(buf[0..n]) catch {};
}

fn typeText(text: []const u8) Failure!void {
    var typing = input.Typing.init(text) orelse return error.BadRequest;
    _ = try makeReady();
    letGo();
    var buf: [input.Typing.part]input.Input = undefined;
    while (typing.next(&buf)) |keys| {
        // Vouy may have come to the front meanwhile.
        if (api.GetForegroundWindow()) |front| if (isVouy(front)) return error.Refused;
        try send(keys);
        api.Sleep(4);
    }
}

fn pressKeys(text: []const u8) Failure!void {
    const combo = desktop.parseCombo(text) orelse return error.BadRequest;
    const front = try makeReady();
    const layout = api.GetKeyboardLayout(api.GetWindowThreadProcessId(front, null));
    const on_layout: i16 = switch (combo.key) {
        .char => |c| if (c < 0x10000) api.VkKeyScanExW(@intCast(c), layout) else -1,
        .named => -1,
    };
    var buf: [8]input.Input = undefined;
    const keys = input.chord(combo, on_layout, &buf) orelse {
        // No key makes it, but it can still be typed.
        const plain = !(combo.mods.ctrl or combo.mods.alt or combo.mods.super);
        return if (plain) typeText(text) else error.BadRequest;
    };
    // Games and remote desktops read the place of a key, not its meaning.
    for (keys) |*k| k.data.key.scan = @truncate(api.MapVirtualKeyExW(k.data.key.vk, 0, layout));
    letGo();
    try send(keys);
}
