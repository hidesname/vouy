//! Opens apps and web pages the way the Start menu does.

const std = @import("std");
const desktop = @import("desktop.zig");
const api = @import("windows_api.zig");
const input = @import("windows_input.zig");

const Failure = desktop.Failure;

const App = struct { name: []const u16, id: []const u16 };

const Job = struct {
    task: enum { list, open } = .list,
    file: ?[:0]const u16 = null,
    done: bool = false,
};

var worker: api.Worker(Job, run) = .{};
/// The Start menu, and when it was read. Only the thread that has the job, or
/// the caller while there is none, touches it.
var memory: std.heap.ArenaAllocator = .init(std.heap.c_allocator);
var apps: std.ArrayList(App) = .empty;
/// What the worker opens now.
var opening: std.heap.ArenaAllocator = .init(std.heap.c_allocator);
var read_at: u64 = 0;

const patience = 15_000;

/// NotFound when the Start menu has no such app.
pub fn find(name: []const u16) Failure!void {
    _ = try search(name);
}

/// Opens an app and returns its full name.
pub fn openApp(name: []const u16) Failure![]const u16 {
    const app = try search(name);
    const job = worker.begin(patience) orelse return error.Refused;
    try open(job, api.wide("shell:AppsFolder\\"), app.id);
    return app.name;
}

/// The whole address goes to the browser as one piece. No command line is made,
/// so `&`, `%26` and `#` are only characters.
pub fn openAddress(url: []const u16) Failure!void {
    const job = worker.begin(patience) orelse return error.Refused;
    try open(job, &.{}, url);
}

fn open(job: *Job, place: []const u16, rest: []const u16) Failure!void {
    _ = opening.reset(.retain_capacity);
    const file = try opening.allocator().allocSentinel(u16, place.len + rest.len, 0);
    @memcpy(file[0..place.len], place);
    @memcpy(file[place.len..], rest);
    job.* = .{ .task = .open, .file = file };
    if (!worker.finish(patience) or !job.done) return error.Refused;
}

fn search(name: []const u16) Failure!App {
    const job = worker.begin(patience) orelse return error.Refused;
    // Installing an app is rare, asking for one is not.
    if (apps.items.len == 0 or api.GetTickCount64() - read_at > 60_000) {
        job.* = .{ .task = .list };
        if (!worker.finish(patience) or !job.done) return error.Refused;
    }
    for (apps.items) |app| if (app.name.len == name.len and startsWith(app.name, name)) return app;
    for (apps.items) |app| if (startsWith(app.name, name)) return app;
    return error.NotFound;
}

pub fn startsWith(text: []const u16, start: []const u16) bool {
    const at_start = 0x00100000;
    return match(text, start, at_start);
}

pub fn contains(text: []const u16, some: []const u16) bool {
    const from_start = 0x00400000;
    return match(text, some, from_start);
}

/// Capital letters count the same, in every script.
fn match(text: []const u16, some: []const u16, how: u32) bool {
    if (some.len == 0 or some.len > text.len) return false;
    return api.FindStringOrdinal(how, text.ptr, @intCast(text.len), some.ptr, @intCast(some.len), 1) >= 0;
}

// Everything below runs on the worker's thread.

fn run(job: *Job) void {
    // The shell wants an apartment of its own, and only while it works: a
    // sleeping thread that keeps one holds up messages to all windows.
    const own_apartment = 0x2 | 0x4;
    if (api.CoInitializeEx(null, own_apartment) < 0) return;
    defer api.CoUninitialize();
    job.done = switch (job.task) {
        .list => list(),
        .open => launch(job.file.?),
    };
}

fn launch(file: [:0]const u16) bool {
    const wait_for_it = 0x100;
    const no_message = 0x400;
    var info: api.SHELLEXECUTEINFOW = .{ .mask = wait_for_it | no_message, .file = file.ptr };
    return api.ShellExecuteExW(&info) != 0;
}

fn list() bool {
    apps = .empty;
    _ = memory.reset(.retain_capacity);
    var raw: ?*anyopaque = null;
    if (api.SHGetKnownFolderItem(&api.apps_folder, 0, null, &api.ShellItem.iid, &raw) < 0) return false;
    const folder: *api.ShellItem = @ptrCast(@alignCast(raw orelse return false));
    defer api.release(folder);
    raw = null;
    if (folder.t.BindToHandler(folder, null, &api.enum_items, &api.ShellItems.iid, &raw) < 0) return false;
    const all: *api.ShellItems = @ptrCast(@alignCast(raw orelse return false));
    defer api.release(all);
    while (true) {
        var one: ?*api.ShellItem = null;
        var n: u32 = 0;
        if (all.t.Next(all, 1, &one, &n) != 0) break;
        const item = one orelse break;
        defer api.release(item);
        const normal_display = 0;
        const parent_relative_parsing = 0x80018001;
        const name = nameOf(item, normal_display) orelse continue;
        const id = nameOf(item, parent_relative_parsing) orelse continue;
        apps.append(memory.allocator(), .{ .name = name, .id = id }) catch return false;
    }
    read_at = api.GetTickCount64();
    return true;
}

fn nameOf(item: *api.ShellItem, kind: u32) ?[]const u16 {
    var out: ?[*:0]u16 = null;
    if (item.t.GetDisplayName(item, kind, &out) < 0) return null;
    const s = out orelse return null;
    defer api.CoTaskMemFree(s);
    return memory.allocator().dupe(u16, input.trim(std.mem.span(s))) catch null;
}
