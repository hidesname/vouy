//! What the Linux driver needs from the system: libraries opened at run time,
//! the clock, small files and starting programs without a shell.

const std = @import("std");
const c = std.c;

extern "c" fn fork() c_int;
extern "c" fn signal(sig: c_int, handler: usize) usize;

/// Opens the first library that is there and fills a struct of functions by
/// their names. Null when the library or one of them is missing. An optional
/// field may be missing.
pub fn load(comptime T: type, files: []const [*:0]const u8) ?T {
    const lib = for (files) |f| {
        if (c.dlopen(f, .{ .LAZY = true })) |h| break h;
    } else return null;
    var t: T = undefined;
    inline for (comptime std.meta.fieldNames(T)) |name| {
        const F = @FieldType(T, name);
        const at = c.dlsym(lib, name);
        if (@typeInfo(F) == .optional) {
            @field(t, name) = if (at) |p| @ptrCast(@alignCast(p)) else null;
        } else @field(t, name) = @ptrCast(@alignCast(at orelse return null));
    }
    return t;
}

/// Milliseconds on a clock that only goes forward.
pub fn now() i64 {
    var ts: c.timespec = undefined;
    _ = c.clock_gettime(.MONOTONIC, &ts);
    return @as(i64, @intCast(ts.sec)) * 1000 + @divTrunc(@as(i64, @intCast(ts.nsec)), 1_000_000);
}

pub fn sleep(ms: u32) void {
    const end = now() + ms;
    var none: [1]c.pollfd = undefined;
    while (true) {
        const left = end - now();
        if (left <= 0) return;
        _ = c.poll(&none, 0, @intCast(left));
    }
}

/// An empty value means the same as none.
pub fn env(name: [*:0]const u8) ?[]const u8 {
    const v = std.mem.span(c.getenv(name) orelse return null);
    return if (v.len == 0) null else v;
}

pub fn io() std.Io {
    return std.Io.Threaded.global_single_threaded.io();
}

pub fn readFile(arena: std.mem.Allocator, path: []const u8, max: usize) ?[]u8 {
    return std.Io.Dir.cwd().readFileAlloc(io(), path, arena, .limited(max)) catch null;
}

/// Writes a file only this person can read. It is never half written.
pub fn writePrivate(arena: std.mem.Allocator, path: []const u8, text: []const u8) !void {
    const dir = std.Io.Dir.cwd();
    if (std.fs.path.dirname(path)) |d| dir.createDirPath(io(), d) catch {};
    const tmp = try std.fmt.allocPrint(arena, "{s}.{d}.tmp", .{ path, c.getpid() });
    dir.deleteFile(io(), tmp) catch {};
    errdefer dir.deleteFile(io(), tmp) catch {};
    {
        const f = try dir.createFile(io(), tmp, .{ .exclusive = true, .permissions = .fromMode(0o600) });
        defer f.close(io());
        try f.writeStreamingAll(io(), text);
    }
    try dir.rename(tmp, dir, path, io());
}

pub fn deleteFile(path: []const u8) void {
    std.Io.Dir.cwd().deleteFile(io(), path) catch {};
}

/// Finds a program in PATH, or takes a full path as it is.
pub fn which(arena: std.mem.Allocator, name: []const u8) ?[:0]const u8 {
    if (name.len == 0) return null;
    if (std.mem.findScalar(u8, name, '/') != null) {
        const full = arena.dupeSentinel(u8, name, 0) catch return null;
        return if (runnable(full)) full else null;
    }
    var dirs = std.mem.splitScalar(u8, env("PATH") orelse "/usr/local/bin:/usr/bin:/bin", ':');
    while (dirs.next()) |d| {
        if (d.len == 0 or inApp(d)) continue;
        const full = std.fmt.allocPrintSentinel(arena, "{s}/{s}", .{ d, name }, 0) catch return null;
        if (runnable(full)) return full;
    }
    return null;
}

fn runnable(path: [:0]const u8) bool {
    if (c.access(path, 1) != 0) return false;
    const st = std.Io.Dir.cwd().statFile(io(), path, .{}) catch return false;
    return st.kind == .file;
}

fn inApp(path: []const u8) bool {
    const app = env("APPDIR") orelse return false;
    return under(path, app);
}

fn under(path: []const u8, dir: []const u8) bool {
    const d = std.mem.trimEnd(u8, dir, "/");
    return d.len > 0 and std.mem.startsWith(u8, path, d) and (path.len == d.len or path[d.len] == '/');
}

/// Another program must not get the AppImage's own libraries. Null drops the
/// variable.
fn outside(arena: std.mem.Allocator, line: [:0]const u8, app: []const u8) !?[:0]const u8 {
    const at = std.mem.findScalar(u8, line, '=') orelse return line;
    for ([_][]const u8{ "APPDIR", "APPIMAGE", "ARGV0", "OWD" }) |own| if (std.mem.eql(u8, line[0..at], own)) return null;
    if (std.mem.find(u8, line[at..], app) == null) return line;
    var kept: std.ArrayList(u8) = .empty;
    try kept.appendSlice(arena, line[0 .. at + 1]);
    var parts = std.mem.splitScalar(u8, line[at + 1 ..], ':');
    while (parts.next()) |p| {
        if (under(p, app)) continue;
        if (kept.items.len > at + 1) try kept.append(arena, ':');
        try kept.appendSlice(arena, p);
    }
    if (kept.items.len == at + 1) return null;
    return try arena.dupeSentinel(u8, kept.items, 0);
}

fn environment(arena: std.mem.Allocator) ![*:null]const ?[*:0]const u8 {
    const app = env("APPDIR") orelse return @ptrCast(c.environ);
    var out: std.ArrayList(?[*:0]const u8) = .empty;
    var i: usize = 0;
    while (c.environ[i]) |line| : (i += 1) {
        if (try outside(arena, std.mem.span(line), app)) |l| try out.append(arena, l.ptr);
    }
    return (try out.toOwnedSliceSentinel(arena, null)).ptr;
}

pub const StartError = error{ NotFound, Refused, OutOfMemory };

/// Starts a program that lives on after Vouy. Every argument arrives as it is.
pub fn start(arena: std.mem.Allocator, argv: []const []const u8) StartError!void {
    if (argv.len == 0) return error.NotFound;
    const path = which(arena, argv[0]) orelse return error.NotFound;
    const args = try arena.allocSentinel(?[*:0]const u8, argv.len, null);
    for (argv, args) |a, *to| to.* = (try arena.dupeSentinel(u8, a, 0)).ptr;
    const vars = try environment(arena);
    const home = c.getenv("HOME");
    var told: [2]c_int = undefined;
    if (c.pipe(&told) != 0) return error.Refused;
    for (told) |fd| _ = c.fcntl(fd, 2, @as(c_int, 1)); // FD_CLOEXEC
    const child = fork();
    if (child == 0) {
        // Only calls that are safe after a fork from here on.
        _ = c.setsid();
        const second = fork();
        if (second != 0) c._exit(if (second < 0) 1 else 0);
        const nothing = c.open("/dev/null", .{ .ACCMODE = .RDWR });
        if (nothing >= 0) for (0..3) |fd| {
            _ = c.dup2(nothing, @intCast(fd));
        };
        _ = signal(13, 0); // The app ignores SIGPIPE, others expect it.
        if (home) |h| _ = c.chdir(h);
        _ = c.execve(path, args.ptr, vars);
        _ = c.write(told[1], "x", 1);
        c._exit(127);
    }
    _ = c.close(told[1]);
    defer _ = c.close(told[0]);
    if (child < 0) return error.Refused;
    _ = c.waitpid(child, null, 0);
    var one: [1]u8 = undefined;
    if (c.read(told[0], &one, 1) > 0) return error.Refused;
}

test "programs outside do not get the AppImage's paths" {
    var a = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer a.deinit();
    const app = "/tmp/.mount_Vouy1";
    try std.testing.expectEqualStrings("PATH=/usr/bin:/bin", (try outside(a.allocator(), "PATH=/tmp/.mount_Vouy1/usr/bin:/usr/bin:/bin", app)).?);
    try std.testing.expect(try outside(a.allocator(), "LD_LIBRARY_PATH=/tmp/.mount_Vouy1/usr/lib", app) == null);
    try std.testing.expect(try outside(a.allocator(), "APPDIR=/tmp/.mount_Vouy1", app) == null);
    try std.testing.expectEqualStrings("X=/tmp/.mount_Vouy12/a", (try outside(a.allocator(), "X=/tmp/.mount_Vouy12/a", app)).?);
}

test "a program gets its arguments unchanged" {
    var a = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer a.deinit();
    const arena = a.allocator();
    const path = try std.fmt.allocPrint(arena, "/tmp/vouy-start-test-{d}", .{c.getpid()});
    defer deleteFile(path);
    const url = "https://a.b/?q=1&r=2%26#x $(id)";
    try start(arena, &.{ "sh", "-c", "printf %s \"$1\" > \"$2.part\" && mv \"$2.part\" \"$2\"", "sh", url, path });
    const end = now() + 3000;
    while (now() < end) : (sleep(10)) if (readFile(arena, path, 4096)) |got| {
        return std.testing.expectEqualStrings(url, got);
    };
    return error.TestUnexpectedResult;
}

test "a missing program is not found" {
    var a = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer a.deinit();
    try std.testing.expectError(error.NotFound, start(a.allocator(), &.{"no-such-program-vouy"}));
}

test "private files are private" {
    var a = std.heap.ArenaAllocator.init(std.testing.allocator);
    defer a.deinit();
    const path = try std.fmt.allocPrint(a.allocator(), "/tmp/vouy-private-test-{d}", .{c.getpid()});
    defer deleteFile(path);
    try writePrivate(a.allocator(), path, "one");
    try writePrivate(a.allocator(), path, "two");
    try std.testing.expectEqualStrings("two", readFile(a.allocator(), path, 10).?);
    const st = try std.Io.Dir.cwd().statFile(io(), path, .{});
    try std.testing.expectEqual(0o600, st.permissions.toMode() & 0o777);
}
