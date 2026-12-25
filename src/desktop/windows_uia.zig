//! Reads the controls of a window through UI Automation, and presses them. All
//! of it runs on one thread of its own, because the elements belong to it.

const std = @import("std");
const api = @import("windows_api.zig");
const input = @import("windows_input.zig");

const Item = struct { role: input.Role, name: []const u8, value: []const u8, focused: bool, cx: i32, cy: i32, handle: u64 };

const Job = struct {
    task: enum { read, press } = .read,
    window: ?api.HWND = null,
    max: usize = 0,
    handle: u64 = 0,
    // The answer.
    items: []const Item = &.{},
    pressed: bool = false,
};

var worker: api.Worker(Job, run) = .{};

/// Longer than UI Automation may take itself, see `connect`.
const patience = 9000;

/// The controls of a window. They stay valid until the next call. Null when the
/// window does not answer.
pub fn read(window: api.HWND, max: usize) ?[]const Item {
    const job = worker.begin(patience) orelse return null;
    job.* = .{ .task = .read, .window = window, .max = max };
    return if (worker.finish(patience)) job.items else null;
}

/// Presses a control without the mouse. False when it takes a real click.
pub fn press(handle: u64) bool {
    const job = worker.begin(1000) orelse return false;
    job.* = .{ .task = .press, .handle = handle };
    // The press may have been felt already, and twice is worse than late.
    return if (worker.finish(patience)) job.pressed else true;
}

// Everything below runs on the worker's thread.

const name_id = 30005;
const type_id = 30003;
const rect_id = 30001;
const focus_id = 30008;
const enabled_id = 30010;
const password_id = 30019;
const offscreen_id = 30022;
const value_id = 30045;
const invoke_id = 10000;
const descendants = 4;

const most_text = 45;
const longest = 90;

const Uia = struct { root: *api.Automation, timed: bool, wanted: *api.Condition, scene: *api.CacheRequest, fresh: *api.CacheRequest };

var uia: ?Uia = null;
var com = false;
var memory: std.heap.ArenaAllocator = .init(std.heap.c_allocator);

/// The controls of the last scenes. An old one makes room for a new one.
const Kept = struct { id: u64 = 0, el: ?*api.Element = null, window: ?api.HWND = null, name: u64 = 0 };
var kept: [1024]Kept = @splat(.{});
var last_id: u64 = 0;

fn run(job: *Job) void {
    if (!com) com = api.CoInitializeEx(null, 0) >= 0;
    if (!com) return;
    if (uia == null) uia = connect();
    const u = uia orelse return;
    switch (job.task) {
        .read => {
            _ = memory.reset(.retain_capacity);
            job.items = readAll(u, job.window.?, job.max) catch &.{};
        },
        .press => job.pressed = pressKept(u, job.handle),
    }
}

fn connect() ?Uia {
    var raw: ?*anyopaque = null;
    const in_process = 1;
    const timed = api.CoCreateInstance(&api.Automation.class8, null, in_process, &api.Automation.iid2, &raw) >= 0 and raw != null;
    if (!timed) {
        raw = null;
        if (api.CoCreateInstance(&api.Automation.class, null, in_process, &api.Automation.iid, &raw) < 0) return null;
    }
    const root: *api.Automation = @ptrCast(@alignCast(raw orelse return null));
    if (timed) {
        _ = root.t.put_ConnectionTimeout(root, 1500);
        _ = root.t.put_TransactionTimeout(root, 5000);
    }
    const wanted = condition(root) orelse return null;
    const scene = request(root, &.{ name_id, type_id, rect_id, focus_id, password_id, offscreen_id, value_id }) orelse return null;
    const fresh = request(root, &.{ name_id, enabled_id }) orelse return null;
    if (fresh.t.AddPattern(fresh, invoke_id) < 0) return null;
    return .{ .root = root, .timed = timed, .wanted = wanted, .scene = scene, .fresh = fresh };
}

fn request(root: *api.Automation, properties: []const i32) ?*api.CacheRequest {
    var out: ?*api.CacheRequest = null;
    if (root.t.CreateCacheRequest(root, &out) < 0) return null;
    const r = out orelse return null;
    for (properties) |p| if (r.t.AddProperty(r, p) < 0) return null;
    return r;
}

/// On the screen, and one of the kinds a scene lists.
fn condition(root: *api.Automation) ?*api.Condition {
    var each: [input.kinds.len]*api.Condition = undefined;
    for (input.kinds, &each) |kind, *slot| slot.* = property(root, type_id, .{ .kind = api.VARIANT.is_int, .data = .{ .int = kind.id } }) orelse return null;
    var any: ?*api.Condition = null;
    if (root.t.CreateOrConditionFromNativeArray(root, &each, each.len, &any) < 0) return null;
    const seen = property(root, offscreen_id, .{ .kind = api.VARIANT.is_bool, .data = .{ .truth = 0 } }) orelse return null;
    var both: ?*api.Condition = null;
    if (root.t.CreateAndCondition(root, seen, any orelse return null, &both) < 0) return null;
    return both;
}

fn property(root: *api.Automation, id: i32, value: api.VARIANT) ?*api.Condition {
    var out: ?*api.Condition = null;
    return if (root.t.CreatePropertyCondition(root, id, value, &out) < 0) null else out;
}

fn readAll(u: Uia, window: api.HWND, max: usize) error{OutOfMemory}![]const Item {
    const arena = memory.allocator();
    var top: ?*api.Element = null;
    if (u.root.t.ElementFromHandle(u.root, window, &top) < 0) return &.{};
    const root = top orelse return &.{};
    defer api.release(root);
    // One question for the whole window. Everything after it reads the answer.
    var found: ?*api.ElementArray = null;
    if (root.t.FindAllBuildCache(root, descendants, u.wanted, u.scene, &found) < 0) return &.{};
    const all = found orelse return &.{};
    defer api.release(all);
    var count: i32 = 0;
    if (all.t.get_Length(all, &count) < 0) return &.{};

    var list: std.ArrayList(Item) = .empty;
    var texts: usize = 0;
    var i: i32 = 0;
    while (i < count and list.items.len < max) : (i += 1) {
        var one: ?*api.Element = null;
        if (all.t.GetElement(all, i, &one) < 0) continue;
        const el = one orelse continue;
        var keeping = false;
        defer if (!keeping) api.release(el);

        if (truth(el, el.t.get_CachedIsOffscreen)) continue;
        var r: api.RECT = undefined;
        if (el.t.get_CachedBoundingRectangle(el, &r) < 0) continue;
        const w = r.right -| r.left;
        const h = r.bottom -| r.top;
        if (w < 4 or h < 4) continue;
        var kind: i32 = 0;
        if (el.t.get_CachedControlType(el, &kind) < 0) continue;
        const role = input.role(kind, truth(el, el.t.get_CachedIsPassword)) orelse continue;
        if (role == .Text) {
            texts += 1;
            if (texts > most_text) continue;
        }
        const label = nameOf(el);
        defer api.SysFreeString(label);
        const name = input.trim(units(label));
        if (name.len == 0 and !input.nameless(role)) continue;
        const item: Item = .{
            .role = role,
            .name = try input.utf8(arena, input.cut(name, longest)),
            .value = if (input.hasValue(role)) try valueOf(arena, el) else "",
            .focused = truth(el, el.t.get_CachedHasKeyboardFocus),
            .cx = r.left +| @divTrunc(w, 2),
            .cy = r.top +| @divTrunc(h, 2),
            .handle = last_id + 1,
        };
        try list.append(arena, item);
        last_id += 1;
        const slot = &kept[last_id % kept.len];
        if (slot.el) |old| api.release(old);
        slot.* = .{ .id = last_id, .el = el, .window = window, .name = hash(units(label)) };
        keeping = true;
    }
    return list.items;
}

fn truth(el: *api.Element, ask: *const fn (*api.Element, *api.BOOL) callconv(.winapi) api.HRESULT) bool {
    var out: api.BOOL = 0;
    return ask(el, &out) >= 0 and out != 0;
}

fn nameOf(el: *api.Element) ?[*]u16 {
    var out: ?[*]u16 = null;
    return if (el.t.get_CachedName(el, &out) < 0) null else out;
}

fn units(s: ?[*]u16) []const u16 {
    return if (s) |p| p[0..api.SysStringLen(p)] else &.{};
}

fn hash(name: []const u16) u64 {
    return std.hash.Wyhash.hash(0, std.mem.sliceAsBytes(name));
}

fn valueOf(arena: std.mem.Allocator, el: *api.Element) error{OutOfMemory}![]const u8 {
    var v: api.VARIANT = .{};
    if (el.t.GetCachedPropertyValue(el, value_id, &v) < 0) return "";
    defer _ = api.VariantClear(&v);
    if (v.kind != api.VARIANT.is_string) return "";
    return input.utf8(arena, input.cut(units(v.data.string), longest));
}

fn pressKept(u: Uia, handle: u64) bool {
    const slot = &kept[handle % kept.len];
    if (handle == 0 or slot.id != handle) return false;
    const el = slot.el orelse return false;
    if (api.IsWindow(slot.window.?) == 0) return forget(slot);
    // Lists use a row again for another entry, so the name has to be the same.
    var updated: ?*api.Element = null;
    if (el.t.BuildUpdatedCache(el, u.fresh, &updated) < 0) return forget(slot);
    const now = updated orelse return false;
    defer api.release(now);
    const label = nameOf(now);
    defer api.SysFreeString(label);
    if (hash(units(label)) != slot.name) return forget(slot);
    if (!truth(now, now.t.get_CachedIsEnabled)) return false;
    var unknown: ?*api.Invoke = null;
    if (now.t.GetCachedPattern(now, invoke_id, &unknown) < 0) return false;
    const pattern = unknown orelse return false;
    defer api.release(pattern);
    var raw: ?*anyopaque = null;
    if (pattern.t.refs.query(pattern, &api.Invoke.iid, &raw) < 0) return false;
    const invoke: *api.Invoke = @ptrCast(@alignCast(raw orelse return false));
    defer api.release(invoke);
    // Some buttons answer only once the dialog they open is closed.
    if (u.timed) _ = u.root.t.put_TransactionTimeout(u.root, 800);
    defer if (u.timed) {
        _ = u.root.t.put_TransactionTimeout(u.root, 5000);
    };
    return felt(invoke.t.Invoke(invoke));
}

fn forget(slot: *Kept) bool {
    if (slot.el) |el| api.release(el);
    slot.* = .{};
    return false;
}

/// Whether the control got the press. Only errors that say it did not lead to a
/// real click, so nothing is pressed twice.
fn felt(hr: api.HRESULT) bool {
    return switch (@as(u32, @bitCast(hr))) {
        0x80040200, // not enabled
        0x80040201, // not available
        0x80040204, // not supported
        0x80131509, // invalid operation
        0x80004001, // not implemented
        0x80004002, // no interface
        0x80070005, // access denied
        0x800706BA, // the program is gone
        => false,
        else => true,
    };
}
