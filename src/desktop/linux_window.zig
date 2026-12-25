//! A window, as every backend of the Linux driver reports it.

const std = @import("std");

pub const Rect = struct { x: i32 = 0, y: i32 = 0, w: i32 = 0, h: i32 = 0 };

pub const Window = struct {
    /// The X11 window, or the number the compositor gives it.
    id: u64 = 0,
    /// KDE's own name for it.
    key: []const u8 = "",
    app: []const u8 = "",
    title: []const u8 = "",
    pid: i32 = 0,
    active: bool = false,
    /// Not on the screen now: minimized or on another desktop.
    away: bool = false,
    maximized: bool = false,
    box: Rect = .{},
    /// Where its content starts, without the title bar the system draws.
    left: i32 = 0,
    top: i32 = 0,

    /// Vouy's own windows are never worked in.
    pub fn mine(w: Window) bool {
        return (w.pid != 0 and w.pid == std.c.getpid()) or isVouy(w.app);
    }
};

pub fn isVouy(app: []const u8) bool {
    return std.ascii.findIgnoreCase(app, "vouy") != null or std.ascii.startsWithIgnoreCase(app, "uy.vo.app");
}

pub const Op = enum { focus, minimize, maximize, close };

/// The window to work in: the active one, or the first behind Vouy. The list
/// starts with the window on top.
pub fn front(list: []const Window) ?Window {
    for (list) |w| if (w.active and !w.mine()) return w;
    for (list) |w| if (!w.mine() and !w.away) return w;
    for (list) |w| if (!w.mine()) return w;
    return null;
}

/// The window a person means: the app's own name first, then a part of the
/// app or the title.
pub fn pick(list: []const Window, app: []const u8, title: []const u8) ?Window {
    if (app.len == 0 and title.len == 0) return null;
    for (list) |w| {
        if (title.len > 0 and !has(w.title, title)) continue;
        if (app.len == 0 or std.ascii.eqlIgnoreCase(w.app, app)) return w;
    }
    for (list) |w| {
        if (title.len > 0 and !has(w.title, title)) continue;
        if (has(w.app, app) or (title.len == 0 and has(w.title, app))) return w;
    }
    return null;
}

fn has(text: []const u8, part: []const u8) bool {
    return part.len > 0 and std.ascii.findIgnoreCase(text, part) != null;
}

const t = std.testing;

test "the window behind Vouy is the front one" {
    const list = [_]Window{
        .{ .id = 1, .app = "uy.vo.app", .active = true },
        .{ .id = 2, .app = "Gimp", .away = true },
        .{ .id = 3, .app = "firefox" },
    };
    try t.expectEqual(3, front(&list).?.id);
    try t.expectEqual(null, front(list[0..1]));
    try t.expect((Window{ .pid = std.c.getpid() }).mine());
    try t.expectEqual(2, front(&.{ .{ .id = 1, .app = "a" }, .{ .id = 2, .app = "b", .active = true } }).?.id);
}

test "a window is picked by app before title" {
    const list = [_]Window{
        .{ .id = 1, .app = "gedit", .title = "firefox notes" },
        .{ .id = 2, .app = "firefox", .title = "Home" },
        .{ .id = 3, .app = "firefox", .title = "Mail" },
    };
    try t.expectEqual(2, pick(&list, "Firefox", "").?.id);
    try t.expectEqual(3, pick(&list, "firefox", "mail").?.id);
    try t.expectEqual(1, pick(&list, "notes", "").?.id);
    try t.expectEqual(3, pick(&list, "", "mail").?.id);
    try t.expectEqual(null, pick(&list, "", ""));
    try t.expectEqual(null, pick(&list, "gimp", ""));
}
