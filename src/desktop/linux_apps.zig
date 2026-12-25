//! Finds installed apps in their `.desktop` files and starts them.

const std = @import("std");
const sys = @import("linux_sys.zig");
const Allocator = std.mem.Allocator;

pub const App = struct {
    id: []const u8 = "",
    name: []const u8 = "",
    exec: []const u8 = "",
    class: []const u8 = "",
    terminal: bool = false,
    hidden: bool = false,
    /// The name asked for is one of this app's names in another language.
    translated: bool = false,
};

/// How well an app fits a name. Lower is better, null is not at all.
const Rank = enum(u8) { name, id, common, start, word };

/// What people call an app, and what its file is called.
const common = [_]struct { []const u8, []const []const u8 }{
    .{ "chrome", &.{ "google-chrome", "google-chrome-stable", "com.google.chrome", "chromium", "chromium-browser", "org.chromium.chromium" } },
    .{ "google chrome", &.{ "google-chrome", "google-chrome-stable", "com.google.chrome", "chromium", "chromium-browser" } },
    .{ "firefox", &.{ "firefox", "org.mozilla.firefox", "firefox_firefox", "firefox-esr" } },
    .{ "brave", &.{ "brave-browser", "com.brave.browser", "brave" } },
    .{ "terminal", &.{ "org.gnome.terminal", "org.gnome.ptyxis", "org.gnome.console", "org.kde.konsole", "kitty", "alacritty", "org.wezfurlong.wezterm", "xterm", "debian-xterm" } },
    .{ "files", &.{ "org.gnome.nautilus", "org.kde.dolphin", "thunar", "nemo", "pcmanfm" } },
    .{ "code", &.{ "code", "com.visualstudio.code", "codium" } },
    .{ "vscode", &.{ "code", "com.visualstudio.code", "codium" } },
    .{ "settings", &.{ "org.gnome.settings", "gnome-control-center", "systemsettings", "org.kde.systemsettings" } },
};

fn parse(arena: Allocator, id: []const u8, text: []const u8, wanted: []const u8) !App {
    var app: App = .{ .id = id };
    var inside = false;
    var lines = std.mem.splitScalar(u8, text, '\n');
    while (lines.next()) |raw| {
        const line = std.mem.trim(u8, raw, " \t\r");
        if (line.len == 0 or line[0] == '#') continue;
        if (line[0] == '[') {
            if (inside) break;
            inside = std.mem.eql(u8, line, "[Desktop Entry]");
            continue;
        }
        if (!inside) continue;
        const at = std.mem.findScalar(u8, line, '=') orelse continue;
        const key = std.mem.trimEnd(u8, line[0..at], " \t");
        const value = std.mem.trimStart(u8, line[at + 1 ..], " \t");
        if (std.mem.eql(u8, key, "Name")) {
            app.name = try unescape(arena, value);
        } else if (std.mem.startsWith(u8, key, "Name[")) {
            if (std.ascii.eqlIgnoreCase(value, wanted)) app.translated = true;
        } else if (std.mem.eql(u8, key, "Exec")) {
            app.exec = try unescape(arena, value);
        } else if (std.mem.eql(u8, key, "StartupWMClass")) {
            app.class = try unescape(arena, value);
        } else if (std.mem.eql(u8, key, "Terminal")) {
            app.terminal = std.mem.eql(u8, value, "true");
        } else if (std.mem.eql(u8, key, "Hidden") or std.mem.eql(u8, key, "NoDisplay")) {
            if (std.mem.eql(u8, value, "true")) app.hidden = true;
        } else if (std.mem.eql(u8, key, "Type")) {
            if (!std.mem.eql(u8, value, "Application")) app.hidden = true;
        }
    }
    return app;
}

fn unescape(arena: Allocator, value: []const u8) ![]const u8 {
    if (std.mem.findScalar(u8, value, '\\') == null) return value;
    var out: std.ArrayList(u8) = .empty;
    var i: usize = 0;
    while (i < value.len) : (i += 1) {
        if (value[i] == '\\' and i + 1 < value.len) {
            i += 1;
            switch (value[i]) {
                's' => try out.append(arena, ' '),
                'n' => try out.append(arena, '\n'),
                't' => try out.append(arena, '\t'),
                'r' => try out.append(arena, '\r'),
                '\\' => try out.append(arena, '\\'),
                else => |c| try out.appendSlice(arena, &.{ '\\', c }),
            }
        } else try out.append(arena, value[i]);
    }
    return out.items;
}

/// Splits an Exec line into arguments and drops the field codes. No shell
/// reads it, so nothing in it is expanded.
pub fn arguments(arena: Allocator, exec: []const u8, name: []const u8) ![]const []const u8 {
    var out: std.ArrayList([]const u8) = .empty;
    var arg: std.ArrayList(u8) = .empty;
    var any = false; // The argument has something other than field codes.
    var quoted = false;
    var i: usize = 0;
    while (i <= exec.len) : (i += 1) {
        const c = if (i < exec.len) exec[i] else 0;
        if (i == exec.len or (!quoted and (c == ' ' or c == '\t' or c == '\n'))) {
            if (any) try out.append(arena, try arg.toOwnedSlice(arena));
            arg.clearRetainingCapacity();
            any = false;
        } else if (c == '"') {
            quoted = !quoted;
            any = true;
        } else if (c == '\\' and quoted and i + 1 < exec.len and std.mem.findScalar(u8, "\"`$\\", exec[i + 1]) != null) {
            i += 1;
            try arg.append(arena, exec[i]);
        } else if (c == '%' and i + 1 < exec.len) {
            i += 1;
            switch (exec[i]) {
                '%' => {
                    try arg.append(arena, '%');
                    any = true;
                },
                'c' => {
                    try arg.appendSlice(arena, name);
                    any = true;
                },
                else => {},
            }
        } else {
            try arg.append(arena, c);
            any = true;
        }
    }
    return out.items;
}

fn rank(app: App, wanted: []const u8) ?Rank {
    if (wanted.len == 0) return null;
    if (app.translated or std.ascii.eqlIgnoreCase(app.name, wanted)) return .name;
    const last = if (std.mem.findScalarLast(u8, app.id, '.')) |d| app.id[d + 1 ..] else app.id;
    if (std.ascii.eqlIgnoreCase(app.id, wanted) or std.ascii.eqlIgnoreCase(last, wanted)) return .id;
    for (common) |c| {
        if (!std.ascii.eqlIgnoreCase(c[0], wanted)) continue;
        for (c[1]) |id| if (std.ascii.eqlIgnoreCase(app.id, id)) return .common;
    }
    if (std.ascii.startsWithIgnoreCase(app.name, wanted)) return .start;
    if (std.ascii.findIgnoreCase(app.name, wanted)) |at| if (app.name[at - 1] == ' ') return .word;
    return null;
}

fn better(a: App, ra: Rank, b: ?App, rb: Rank) bool {
    const old = b orelse return true;
    if (ra != rb) return @backingInt(ra) < @backingInt(rb);
    return a.name.len < old.name.len;
}

/// The app with this name. `exact` leaves out names that only start with it.
pub fn find(arena: Allocator, asked: []const u8, exact: bool) ?App {
    var wanted = std.mem.trim(u8, asked, " \t\n");
    if (std.ascii.endsWithIgnoreCase(wanted, ".desktop")) wanted = wanted[0 .. wanted.len - 8];
    if (wanted.len == 0 or std.mem.findScalar(u8, wanted, '/') != null) return null;
    var search: Search = .{ .arena = arena, .wanted = wanted, .exact = exact };
    const home = sys.env("HOME") orelse "";
    if (sys.env("XDG_DATA_HOME")) |d| search.scan(d) else search.scan(join(arena, home, ".local/share"));
    var dirs = std.mem.splitScalar(u8, sys.env("XDG_DATA_DIRS") orelse "/usr/local/share:/usr/share", ':');
    while (dirs.next()) |d| search.scan(d);
    for ([_][]const u8{ "/usr/local/share", "/usr/share", "/var/lib/flatpak/exports/share", "/var/lib/snapd/desktop", join(arena, home, ".local/share/flatpak/exports/share") }) |d| search.scan(d);
    return search.best;
}

fn join(arena: Allocator, a: []const u8, b: []const u8) []const u8 {
    return std.fs.path.join(arena, &.{ a, b }) catch "";
}

const Search = struct {
    arena: Allocator,
    wanted: []const u8,
    exact: bool,
    best: ?App = null,
    rank: Rank = .word,
    /// The first folder with a file wins, as the desktop does it.
    seen: std.StringHashMapUnmanaged(void) = .empty,

    fn scan(s: *Search, base: []const u8) void {
        if (base.len == 0 or base[0] != '/') return;
        s.folder(join(s.arena, base, "applications"), "", 0) catch {};
    }

    fn folder(s: *Search, path: []const u8, prefix: []const u8, depth: u8) !void {
        const io = sys.io();
        const dir = std.Io.Dir.openDirAbsolute(io, path, .{ .iterate = true }) catch return;
        defer dir.close(io);
        var it = dir.iterate();
        while (it.next(io) catch null) |e| {
            if (e.kind == .directory and depth < 2) {
                const name = try s.arena.dupe(u8, e.name);
                try s.folder(join(s.arena, path, name), try std.fmt.allocPrint(s.arena, "{s}{s}-", .{ prefix, name }), depth + 1);
            }
            if (!std.mem.endsWith(u8, e.name, ".desktop")) continue;
            const id = try std.fmt.allocPrint(s.arena, "{s}{s}", .{ prefix, e.name[0 .. e.name.len - 8] });
            if ((try s.seen.getOrPut(s.arena, id)).found_existing) continue;
            const text = dir.readFileAlloc(io, e.name, s.arena, .limited(256 * 1024)) catch continue;
            const app = try parse(s.arena, id, text, s.wanted);
            if (app.hidden or app.exec.len == 0) continue;
            const r = rank(app, s.wanted) orelse continue;
            if (s.exact and r != .name and r != .id) continue;
            if (better(app, r, s.best, s.rank)) {
                s.best = app;
                s.rank = r;
            }
        }
    }
};

pub fn has(arena: Allocator, name: []const u8) bool {
    const low = lower(arena, name);
    if (low.len == 0 or std.mem.findScalar(u8, low, '/') != null) return false;
    return find(arena, name, true) != null or sys.which(arena, low) != null;
}

fn lower(arena: Allocator, name: []const u8) []const u8 {
    return std.ascii.allocLowerString(arena, std.mem.trim(u8, name, " \t\n")) catch "";
}

/// Starts the app, or a program in PATH with that name.
pub fn open(arena: Allocator, name: []const u8, app: ?App) sys.StartError!void {
    if (app) |a| {
        const args = arguments(arena, a.exec, a.name) catch return error.OutOfMemory;
        if (!a.terminal) return sys.start(arena, args);
        for ([_][]const []const u8{ &.{"xdg-terminal-exec"}, &.{ "x-terminal-emulator", "-e" }, &.{ "konsole", "-e" }, &.{ "gnome-terminal", "--" }, &.{ "xterm", "-e" } }) |term| {
            return sys.start(arena, try std.mem.concat(arena, []const u8, &.{ term, args })) catch |e| if (e == error.NotFound) continue else e;
        }
        return error.NotFound;
    }
    const low = lower(arena, name);
    if (std.mem.findScalar(u8, low, '/') != null) return error.NotFound;
    return sys.start(arena, &.{low});
}

const t = std.testing;

fn expectArguments(exec: []const u8, want: []const []const u8) !void {
    var a = std.heap.ArenaAllocator.init(t.allocator);
    defer a.deinit();
    const got = try arguments(a.allocator(), exec, "My App");
    try t.expectEqual(want.len, got.len);
    for (want, got) |w, g| try t.expectEqualStrings(w, g);
}

test "an Exec line becomes arguments" {
    try expectArguments("firefox %u", &.{"firefox"});
    try expectArguments("/usr/bin/google-chrome-stable --incognito %U", &.{ "/usr/bin/google-chrome-stable", "--incognito" });
    try expectArguments("\"/opt/My App/run\" --title=%c --x=%% %i %k", &.{ "/opt/My App/run", "--title=My App", "--x=%" });
    try expectArguments("sh -c \"echo \\\"\\$HOME\\\" ; ls\"", &.{ "sh", "-c", "echo \"$HOME\" ; ls" });
    try expectArguments("app \"\" a;b $(x) `y`", &.{ "app", "", "a;b", "$(x)", "`y`" });
    try expectArguments("", &.{});
    try expectArguments("app %", &.{ "app", "%" });
}

test "a desktop file is read" {
    var a = std.heap.ArenaAllocator.init(t.allocator);
    defer a.deinit();
    const text =
        \\# comment
        \\[Desktop Entry]
        \\Type=Application
        \\Name=Text Editor
        \\Name[ar]=محرر
        \\Exec=gedit\s%U
        \\Terminal=false
        \\StartupWMClass=Gedit
        \\[Desktop Action new]
        \\Name=New Window
        \\Exec=gedit --new
    ;
    const app = try parse(a.allocator(), "org.gnome.gedit", text, "محرر");
    try t.expectEqualStrings("Text Editor", app.name);
    try t.expectEqualStrings("gedit %U", app.exec);
    try t.expectEqualStrings("Gedit", app.class);
    try t.expect(app.translated and !app.hidden and !app.terminal);
    try t.expect((try parse(a.allocator(), "x", "[Desktop Entry]\nNoDisplay=true\n", "x")).hidden);
}

test "the exact name wins over a longer one" {
    const files: App = .{ .id = "org.gnome.Nautilus", .name = "Files" };
    try t.expectEqual(.name, rank(files, "files").?);
    try t.expectEqual(.id, rank(files, "nautilus").?);
    try t.expectEqual(.common, rank(.{ .id = "google-chrome", .name = "Google Chrome" }, "chrome").?);
    try t.expectEqual(.start, rank(.{ .id = "x", .name = "Firefox Web Browser" }, "Firefox").?);
    try t.expectEqual(.word, rank(.{ .id = "x", .name = "Visual Studio" }, "studio").?);
    try t.expectEqual(null, rank(.{ .id = "x", .name = "Profiles" }, "files"));
    try t.expect(better(.{ .name = "Files" }, .name, .{ .name = "File" }, .start));
    try t.expect(!better(.{ .name = "Firefox Nightly" }, .start, .{ .name = "Firefox" }, .start));
}
