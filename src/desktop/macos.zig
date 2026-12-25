//! macOS: Accessibility for reading and pressing, CGEvent for the mouse and keys.

const std = @import("std");
const desktop = @import("desktop.zig");
const Failure = desktop.Failure;
const Allocator = std.mem.Allocator;

const Ref = *const anyopaque;
const Point = extern struct { x: f64, y: f64 };
const Size = extern struct { w: f64, h: f64 };
const Rect = extern struct { at: Point, size: Size };
const Range = extern struct { at: isize, len: isize };

const c = struct {
    extern "c" fn CFRelease(Ref) void;
    extern "c" fn CFRetain(Ref) Ref;
    extern "c" fn CFGetTypeID(Ref) usize;
    extern "c" fn CFStringGetTypeID() usize;
    extern "c" fn CFArrayGetTypeID() usize;
    extern "c" fn CFNumberGetTypeID() usize;
    extern "c" fn CFBooleanGetTypeID() usize;
    extern "c" fn CFBooleanGetValue(Ref) u8;
    extern "c" fn CFNumberGetValue(Ref, isize, *anyopaque) u8;
    extern "c" fn CFArrayGetCount(Ref) isize;
    extern "c" fn CFArrayGetValueAtIndex(Ref, isize) ?Ref;
    extern "c" fn CFArrayCreate(?Ref, [*]const Ref, isize, ?*const anyopaque) ?Ref;
    extern "c" fn CFDictionaryGetValue(Ref, Ref) ?Ref;
    extern "c" fn CFStringCreateWithBytes(?Ref, [*]const u8, isize, u32, u8) ?Ref;
    extern "c" fn CFStringGetLength(Ref) isize;
    extern "c" fn CFStringGetBytes(Ref, Range, u32, u8, u8, [*]u8, isize, *isize) isize;
    extern "c" fn CFDataGetBytePtr(Ref) ?*const anyopaque;
    extern "c" fn CFURLCreateWithBytes(?Ref, [*]const u8, isize, u32, ?Ref) ?Ref;
    extern "c" fn LSOpenCFURLRef(Ref, ?*?Ref) i32;
    extern "c" const kCFBooleanTrue: Ref;
    extern "c" const kCFTypeArrayCallBacks: anyopaque;

    extern "c" fn AXIsProcessTrusted() u8;
    extern "c" fn AXUIElementCreateApplication(c_int) ?Ref;
    extern "c" fn AXUIElementGetTypeID() usize;
    extern "c" fn AXUIElementSetMessagingTimeout(Ref, f32) i32;
    extern "c" fn AXUIElementCopyAttributeValue(Ref, Ref, *?Ref) i32;
    extern "c" fn AXUIElementSetAttributeValue(Ref, Ref, Ref) i32;
    extern "c" fn AXUIElementCopyMultipleAttributeValues(Ref, Ref, u32, *?Ref) i32;
    extern "c" fn AXUIElementCopyActionNames(Ref, *?Ref) i32;
    extern "c" fn AXUIElementPerformAction(Ref, Ref) i32;
    extern "c" fn AXValueGetTypeID() usize;
    extern "c" fn AXValueGetValue(Ref, u32, *anyopaque) u8;

    extern "c" fn CGWindowListCopyWindowInfo(u32, u32) ?Ref;
    extern "c" const kCGWindowLayer: Ref;
    extern "c" const kCGWindowOwnerPID: Ref;
    extern "c" const kCGWindowOwnerName: Ref;
    extern "c" const kCGWindowAlpha: Ref;
    extern "c" fn CGGetActiveDisplayList(u32, [*]u32, *u32) i32;
    extern "c" fn CGMainDisplayID() u32;
    extern "c" fn CGDisplayBounds(u32) Rect;
    extern "c" fn CGEventSourceCreate(i32) ?Ref;
    extern "c" fn CGEventCreate(?Ref) ?Ref;
    extern "c" fn CGEventGetLocation(Ref) Point;
    extern "c" fn CGEventCreateMouseEvent(?Ref, u32, Point, u32) ?Ref;
    extern "c" fn CGEventCreateKeyboardEvent(?Ref, u16, bool) ?Ref;
    extern "c" fn CGEventCreateScrollWheelEvent2(?Ref, u32, u32, i32, i32, i32) ?Ref;
    extern "c" fn CGEventKeyboardSetUnicodeString(Ref, c_ulong, [*]const u16) void;
    extern "c" fn CGEventSetIntegerValueField(Ref, u32, i64) void;
    extern "c" fn CGEventSetFlags(Ref, u64) void;
    extern "c" fn CGEventPost(u32, Ref) void;

    extern "c" fn TISCopyCurrentKeyboardLayoutInputSource() ?Ref;
    extern "c" fn TISCopyCurrentASCIICapableKeyboardLayoutInputSource() ?Ref;
    extern "c" fn TISGetInputSourceProperty(Ref, Ref) ?Ref;
    extern "c" const kTISPropertyUnicodeKeyLayoutData: Ref;
    extern "c" fn LMGetKbdType() u8;
    extern "c" fn UCKeyTranslate(*const anyopaque, u16, u16, u32, u32, u32, *u32, c_ulong, *c_ulong, [*]u16) i32;

    extern "c" fn pthread_main_np() c_int;
    extern "c" const _dispatch_main_q: anyopaque;
    extern "c" fn dispatch_sync_f(*const anyopaque, ?*anyopaque, *const fn (?*anyopaque) callconv(.c) void) void;
    extern "c" fn usleep(c_uint) c_int;
    extern "c" fn getpid() c_int;
    extern "c" fn clock_gettime_nsec_np(c_uint) u64;
};

const utf8 = 0x08000100;

fn now() u64 {
    return c.clock_gettime_nsec_np(4) / std.time.ns_per_ms;
}

fn string(text: []const u8) Failure!Ref {
    return c.CFStringCreateWithBytes(null, text.ptr, @intCast(text.len), utf8, 0) orelse error.BadRequest;
}

/// Attribute names, made once and kept.
fn name(comptime text: []const u8) Ref {
    const Kept = struct {
        var ref: ?Ref = null;
        const for_text = text;
    };
    if (Kept.ref == null) Kept.ref = c.CFStringCreateWithBytes(null, Kept.for_text.ptr, Kept.for_text.len, utf8, 0);
    return Kept.ref.?;
}

fn read(el: Ref, attribute: Ref) ?Ref {
    var out: ?Ref = null;
    if (c.AXUIElementCopyAttributeValue(el, attribute, &out) != 0) return null;
    return out;
}

fn is(value: ?Ref, kind: usize) bool {
    return if (value) |v| c.CFGetTypeID(v) == kind else false;
}

/// The text of a value, trimmed, at most `max` bytes and never half a letter.
fn copyText(arena: Allocator, value: ?Ref, max: usize) Failure![]const u8 {
    if (!is(value, c.CFStringGetTypeID())) return "";
    const len = c.CFStringGetLength(value.?);
    const buf = try arena.alloc(u8, max);
    var used: isize = 0;
    // Stops before a letter that does not fit.
    _ = c.CFStringGetBytes(value.?, .{ .at = 0, .len = @min(len, @as(isize, @intCast(max))) }, utf8, '?', 0, buf.ptr, @intCast(max), &used);
    return std.mem.trim(u8, buf[0..@intCast(used)], " \n\r\t");
}

fn integer(dict: Ref, key: Ref) ?i64 {
    const v = c.CFDictionaryGetValue(dict, key) orelse return null;
    var n: i64 = 0;
    return if (is(v, c.CFNumberGetTypeID()) and c.CFNumberGetValue(v, 4, &n) != 0) n else null;
}

const App = struct { pid: c_int, title: []const u8, behind: bool };

/// The app to work in: the one in front, or the one behind Vouy.
fn target(arena: Allocator) Failure!?App {
    const list = c.CGWindowListCopyWindowInfo(1 | 16, 0) orelse return null;
    defer c.CFRelease(list);
    const me = c.getpid();
    var behind = false;
    for (0..@intCast(c.CFArrayGetCount(list))) |i| {
        const w = c.CFArrayGetValueAtIndex(list, @intCast(i)) orelse continue;
        if (integer(w, c.kCGWindowLayer) != 0) continue;
        const pid: c_int = @intCast(integer(w, c.kCGWindowOwnerPID) orelse continue);
        if (pid == me) {
            behind = true;
            continue;
        }
        return .{ .pid = pid, .title = try copyText(arena, c.CFDictionaryGetValue(w, c.kCGWindowOwnerName), 120), .behind = behind };
    }
    return null;
}

const Place = struct {
    boxes: [8]Rect = undefined,
    len: u32 = 0,

    fn load() Place {
        var ids: [8]u32 = undefined;
        var p: Place = .{};
        _ = c.CGGetActiveDisplayList(ids.len, &ids, &p.len);
        for (0..p.len) |i| p.boxes[i] = c.CGDisplayBounds(ids[i]);
        return p;
    }

    fn holds(p: *const Place, x: f64, y: f64) bool {
        for (p.boxes[0..p.len]) |b| if (x >= b.at.x and y >= b.at.y and x < b.at.x + b.size.w and y < b.at.y + b.size.h) return true;
        return false;
    }

    fn touches(p: *const Place, r: Rect) bool {
        for (p.boxes[0..p.len]) |b| if (r.at.x < b.at.x + b.size.w and r.at.x + r.size.w > b.at.x and r.at.y < b.at.y + b.size.h and r.at.y + r.size.h > b.at.y) return true;
        return false;
    }
};

/// Controls of the last scenes, so one can be pressed later. Oldest go first.
const Known = struct {
    var slots: [1024]?Ref = @splat(null);
    var next: u64 = 1;

    fn keep(el: Ref) u64 {
        const slot = &slots[next % slots.len];
        if (slot.*) |old| c.CFRelease(old);
        slot.* = c.CFRetain(el);
        next += 1;
        return next - 1;
    }

    fn get(handle: u64) ?Ref {
        if (handle == 0 or handle >= next or next - handle >= slots.len) return null;
        return slots[handle % slots.len];
    }
};

const Role = enum {
    AXButton, AXTextField, AXTextArea, AXSecureTextField, AXLink, AXCheckBox, AXRadioButton, AXPopUpButton, AXMenuButton,
    AXComboBox, AXSlider, AXMenuItem, AXTab, AXDisclosureTriangle, AXSwitch, AXRow, AXCell, AXIncrementor, AXColorWell,
    AXDockItem, AXStaticText, AXHeading, AXTable, AXOutline, AXList, AXMenu, other,

    fn control(r: Role) bool {
        return @intFromEnum(r) < @intFromEnum(Role.AXStaticText);
    }
    fn field(r: Role) bool {
        return r == .AXTextField or r == .AXTextArea or r == .AXSecureTextField;
    }
};

const Item = struct { role: Role, name: []const u8, value: []const u8 = "", focused: bool = false, box: Rect, el: Ref };
const Node = struct { el: Ref, owner: ?usize, top: bool };

fn scene(arena: Allocator, req: desktop.Request, json: *desktop.Answer) Failure!void {
    if (c.AXIsProcessTrusted() == 0) return error.NotAllowed;
    const app = try target(arena) orelse {
        try field(json, "app", "");
        try field(json, "title", "");
        try json.objectField("elements");
        try json.write(&[_]u8{});
        return;
    };
    const root = c.AXUIElementCreateApplication(app.pid) orelse return error.NotFound;
    defer c.CFRelease(root);
    _ = c.AXUIElementSetMessagingTimeout(root, 0.25);
    wake(root, app.pid);

    // Everything copied from the app is let go of at the end.
    var held: std.ArrayList(Ref) = .empty;
    defer for (held.items) |h| c.CFRelease(h);
    var queue: std.ArrayList(Node) = .empty;
    var title: []const u8 = "";
    if (read(root, name("AXFocusedWindow")) orelse read(root, name("AXMainWindow"))) |win| {
        try held.append(arena, win);
        if (is(win, c.AXUIElementGetTypeID())) {
            if (read(win, name("AXTitle"))) |t| {
                defer c.CFRelease(t);
                title = try copyText(arena, t, 160);
            }
            try queue.append(arena, .{ .el = win, .owner = null, .top = true });
        }
    }
    if (read(root, name("AXChildren"))) |kids| {
        try held.append(arena, kids);
        if (is(kids, c.CFArrayGetTypeID())) for (0..@intCast(c.CFArrayGetCount(kids))) |i| {
            const kid = c.CFArrayGetValueAtIndex(kids, @intCast(i)) orelse continue;
            const role = read(kid, name("AXRole")) orelse continue;
            defer c.CFRelease(role);
            if (std.mem.eql(u8, try copyText(arena, role, 40), "AXMenu")) try queue.append(arena, .{ .el = kid, .owner = null, .top = true });
        };
    }

    const asked = [_]Ref{
        name("AXRole"),     name("AXSubrole"), name("AXTitle"), name("AXDescription"), name("AXValue"),    name("AXPosition"),
        name("AXSize"),     name("AXFocused"), name("AXPlaceholderValue"), name("AXChildren"), name("AXHelp"),
    };
    const wanted = c.CFArrayCreate(null, &asked, asked.len, &c.kCFTypeArrayCallBacks) orelse return error.OutOfMemory;
    defer c.CFRelease(wanted);

    const screens = Place.load();
    var items: std.ArrayList(Item) = .empty;
    var texts: usize = 0;
    const end = now() + 220;
    var at: usize = 0;
    while (at < queue.items.len and at < 2500 and items.items.len < req.max_items and now() < end) : (at += 1) {
        const node = queue.items[at];
        var out: ?Ref = null;
        if (c.AXUIElementCopyMultipleAttributeValues(node.el, wanted, 0, &out) != 0) continue;
        const v = out orelse continue;
        try held.append(arena, v);
        if (c.CFArrayGetCount(v) != asked.len) continue;
        const get = struct {
            fn f(list: Ref, i: isize) ?Ref {
                return c.CFArrayGetValueAtIndex(list, i);
            }
        }.f;
        const said = try copyText(arena, get(v, 0), 40);
        var role = std.meta.stringToEnum(Role, said) orelse .other;
        if (std.mem.eql(u8, try copyText(arena, get(v, 1), 40), "AXSecureTextField")) role = .AXSecureTextField;
        var box: Rect = .{ .at = .{ .x = 0, .y = 0 }, .size = .{ .w = 0, .h = 0 } };
        if (is(get(v, 5), c.AXValueGetTypeID())) _ = c.AXValueGetValue(get(v, 5).?, 1, &box.at);
        if (is(get(v, 6), c.AXValueGetTypeID())) _ = c.AXValueGetValue(get(v, 6).?, 2, &box.size);
        if (!node.top and box.size.w > 0 and !screens.touches(box)) continue;
        const seen = box.size.w > 3 and box.size.h > 3 and screens.holds(box.at.x + box.size.w / 2, box.at.y + box.size.h / 2);

        var owner = node.owner;
        if (role.control() and seen) {
            var label: []const u8 = "";
            for ([_]isize{ 2, 3, 8, 10 }) |i| {
                label = try copyText(arena, get(v, i), 90);
                if (label.len > 0) break;
            }
            var value: []const u8 = if (role == .AXSecureTextField) "" else try copyText(arena, get(v, 4), 90);
            if (value.len == 0 and (role == .AXCheckBox or role == .AXRadioButton or role == .AXSwitch)) {
                if (truth(get(v, 4))) |on| value = if (on) "on" else "off";
            }
            if (label.len == 0 and (role == .AXButton or role == .AXLink)) {
                label = value;
                value = "";
            }
            try items.append(arena, .{ .role = role, .name = label, .value = value, .focused = truth(get(v, 7)) orelse false, .box = box, .el = node.el });
            owner = items.items.len - 1;
            if (role.field()) continue;
        } else if (role == .AXStaticText or role == .AXHeading) {
            if (!seen) continue;
            var text: []const u8 = "";
            for ([_]isize{ 4, 2, 3 }) |i| {
                text = try copyText(arena, get(v, i), 90);
                if (text.len > 0) break;
            }
            if (text.len == 0) continue;
            if (owner) |o| {
                const it = &items.items[o];
                if (it.name.len < 60 and std.mem.indexOf(u8, it.name, text) == null)
                    it.name = if (it.name.len == 0) text else try std.mem.concat(arena, u8, &.{ it.name, ", ", text });
            } else if (texts < 45) {
                texts += 1;
                try items.append(arena, .{ .role = .AXStaticText, .name = text, .box = box, .el = node.el });
            }
            continue;
        }
        var kids = get(v, 9);
        if (role == .AXTable or role == .AXOutline or role == .AXList) {
            if (read(node.el, name("AXVisibleRows")) orelse read(node.el, name("AXVisibleChildren"))) |rows| {
                try held.append(arena, rows);
                if (is(rows, c.CFArrayGetTypeID()) and c.CFArrayGetCount(rows) > 0) kids = rows;
            }
        }
        if (is(kids, c.CFArrayGetTypeID())) for (0..@intCast(@min(120, c.CFArrayGetCount(kids.?)))) |i| {
            const kid = c.CFArrayGetValueAtIndex(kids.?, @intCast(i)) orelse continue;
            try queue.append(arena, .{ .el = kid, .owner = owner, .top = false });
        };
    }

    std.mem.sort(Item, items.items, {}, before);
    try field(json, "app", app.title);
    try field(json, "title", title);
    try json.objectField("elements");
    try json.beginArray();
    var rows: std.StringHashMapUnmanaged(void) = .empty;
    for (items.items) |it| {
        if (it.name.len == 0 and !it.role.field()) continue;
        // A cell that says the same as its row is one thing.
        if ((it.role == .AXRow or it.role == .AXCell) and (try rows.getOrPut(arena, it.name)).found_existing) continue;
        try json.write(.{
            .role = @tagName(it.role),
            .name = it.name,
            .value = it.value,
            .focused = it.focused,
            .cx = @round(it.box.at.x + it.box.size.w / 2),
            .cy = @round(it.box.at.y + it.box.size.h / 2),
            .handle = Known.keep(it.el),
        });
    }
    try json.endArray();
}

/// Reading order: rows from the top, each from the left.
fn before(_: void, a: Item, b: Item) bool {
    const row = struct {
        fn f(r: Rect) f64 {
            return @floor((r.at.y + r.size.h / 2) / 12);
        }
    }.f;
    if (row(a.box) != row(b.box)) return row(a.box) < row(b.box);
    return a.box.at.x < b.box.at.x;
}

fn truth(value: ?Ref) ?bool {
    if (is(value, c.CFBooleanGetTypeID())) return c.CFBooleanGetValue(value.?) != 0;
    var n: i64 = 0;
    if (is(value, c.CFNumberGetTypeID()) and c.CFNumberGetValue(value.?, 4, &n) != 0) return n != 0;
    return null;
}

/// Electron and Chrome only describe their pages when asked to.
fn wake(root: Ref, pid: c_int) void {
    const Woken = struct {
        var pids: [64]c_int = @splat(0);
        var at: usize = 0;
    };
    if (std.mem.indexOfScalar(c_int, &Woken.pids, pid) != null) return;
    Woken.pids[Woken.at % Woken.pids.len] = pid;
    Woken.at += 1;
    _ = c.AXUIElementSetAttributeValue(root, name("AXManualAccessibility"), c.kCFBooleanTrue);
    _ = c.AXUIElementSetAttributeValue(root, name("AXEnhancedUserInterface"), c.kCFBooleanTrue);
}

fn field(json: *desktop.Answer, key: []const u8, value: anytype) Failure!void {
    try json.objectField(key);
    try json.write(value);
}

/// Keys and clicks must land in the app behind, not in Vouy.
fn makeReady(arena: Allocator) Failure!void {
    if (c.AXIsProcessTrusted() == 0) return error.NotAllowed;
    const app = try target(arena) orelse return;
    if (!app.behind) return;
    const root = c.AXUIElementCreateApplication(app.pid) orelse return;
    defer c.CFRelease(root);
    _ = c.AXUIElementSetMessagingTimeout(root, 0.25);
    _ = c.AXUIElementSetAttributeValue(root, name("AXFrontmost"), c.kCFBooleanTrue);
    const end = now() + 300;
    while (now() < end) {
        const front = read(root, name("AXFrontmost"));
        defer if (front) |f| c.CFRelease(f);
        if (truth(front) orelse false) return;
        _ = c.usleep(8000);
    }
}

fn press(handle: u64) bool {
    const el = Known.get(handle) orelse return false;
    _ = c.AXUIElementSetMessagingTimeout(el, 0.5);
    var buf: [256]u8 = undefined;
    var fixed = std.heap.FixedBufferAllocator.init(&buf);
    const role = read(el, name("AXRole")) orelse return false;
    defer c.CFRelease(role);
    // A field needs a real click, which also places the caret.
    switch (std.meta.stringToEnum(Role, copyText(fixed.allocator(), role, 40) catch return false) orelse .other) {
        .AXTextField, .AXTextArea, .AXSecureTextField, .AXComboBox, .AXRow, .AXCell => return false,
        else => {},
    }
    // -25204: an opened menu holds the answer back until it closes.
    const done = c.AXUIElementPerformAction(el, name("AXPress"));
    return done == 0 or done == -25204;
}

const Mouse = struct {
    fn post(kind: u32, at: Point, button: u32, clicks: i64) Failure!void {
        const ev = c.CGEventCreateMouseEvent(source(), kind, at, button) orelse return error.Refused;
        defer c.CFRelease(ev);
        if (clicks > 0) c.CGEventSetIntegerValueField(ev, 1, clicks);
        c.CGEventPost(0, ev);
    }
};

fn source() ?Ref {
    const Kept = struct {
        var ref: ?Ref = null;
    };
    if (Kept.ref == null) Kept.ref = c.CGEventSourceCreate(1);
    return Kept.ref;
}

fn keyEvent(code: u16, down: bool, flags: u64, units: []const u16) Failure!void {
    const ev = c.CGEventCreateKeyboardEvent(source(), code, down) orelse return error.Refused;
    defer c.CFRelease(ev);
    c.CGEventSetFlags(ev, flags);
    if (units.len > 0) c.CGEventKeyboardSetUnicodeString(ev, units.len, units.ptr);
    c.CGEventPost(0, ev);
}

fn typeText(text: []const u8) Failure!void {
    const view = std.unicode.Utf8View.init(text) catch return error.BadRequest;
    var it = view.iterator();
    var chunk: [16]u16 = undefined;
    var len: usize = 0;
    while (it.nextCodepoint()) |cp| {
        const special: ?u16 = switch (cp) {
            '\n' => 36,
            '\t' => 48,
            '\r' => continue,
            else => null,
        };
        if (len > 0 and (special != null or len + 2 > chunk.len)) {
            try stroke(0, 0, chunk[0..len]);
            len = 0;
        }
        if (special) |code| {
            try stroke(code, 0, &.{});
        } else if (cp < 0x10000) {
            chunk[len] = @intCast(cp);
            len += 1;
        } else {
            chunk[len] = @intCast(0xD800 + ((cp - 0x10000) >> 10));
            chunk[len + 1] = @intCast(0xDC00 + ((cp - 0x10000) & 0x3FF));
            len += 2;
        }
    }
    if (len > 0) try stroke(0, 0, chunk[0..len]);
}

fn stroke(code: u16, flags: u64, units: []const u16) Failure!void {
    try keyEvent(code, true, flags, units);
    try keyEvent(code, false, flags, units);
    _ = c.usleep(1500);
}

const shift_flag = 1 << 17;
const option_flag = 1 << 19;
const Found = struct { code: u16, flags: u64 };
const Search = struct { char: u21, found: ?Found = null };

/// The key that writes a character on the layout in use. Layouts without
/// Latin letters, such as Arabic, use the Latin one behind them, as macOS does.
fn keyFor(char: u21) ?Found {
    var s: Search = .{ .char = char };
    // The input source may only be read on the main thread.
    if (c.pthread_main_np() != 0) search(&s) else c.dispatch_sync_f(&c._dispatch_main_q, &s, search);
    return s.found;
}

fn search(ctx: ?*anyopaque) callconv(.c) void {
    const s: *Search = @ptrCast(@alignCast(ctx.?));
    for ([_]?Ref{ c.TISCopyCurrentKeyboardLayoutInputSource(), c.TISCopyCurrentASCIICapableKeyboardLayoutInputSource() }) |maybe| {
        const input = maybe orelse continue;
        defer c.CFRelease(input);
        if (s.found != null) continue;
        const data = c.TISGetInputSourceProperty(input, c.kTISPropertyUnicodeKeyLayoutData) orelse continue;
        s.found = inLayout(c.CFDataGetBytePtr(data) orelse continue, s.char);
    }
}

fn inLayout(layout: *const anyopaque, char: u21) ?Found {
    for ([_]struct { u32, u64 }{ .{ 0, 0 }, .{ 2, shift_flag }, .{ 8, option_flag } }) |level| {
        for (0..51) |code| {
            var dead: u32 = 0;
            var len: c_ulong = 0;
            var units: [4]u16 = undefined;
            if (c.UCKeyTranslate(layout, @intCast(code), 0, level[0], c.LMGetKbdType(), 1, &dead, units.len, &len, &units) != 0) continue;
            if (len == 1 and units[0] == char) return .{ .code = @intCast(code), .flags = level[1] };
        }
    }
    return null;
}

fn pressKey(text: []const u8) Failure!void {
    const combo = desktop.parseCombo(text) orelse return error.BadRequest;
    const key: Found = switch (combo.key) {
        .char => |ch| keyFor(ch) orelse return error.NotFound,
        .named => |n| .{ .flags = 0, .code = switch (n) {
            .enter => 36, .tab => 48, .space => 49, .backspace => 51, .delete => 117, .escape => 53,
            .home => 115, .end => 119, .page_up => 116, .page_down => 121,
            .left => 123, .right => 124, .down => 125, .up => 126,
            .f1 => 122, .f2 => 120, .f3 => 99, .f4 => 118, .f5 => 96, .f6 => 97,
            .f7 => 98, .f8 => 100, .f9 => 101, .f10 => 109, .f11 => 103, .f12 => 111,
        } },
    };
    var flags = key.flags;
    if (combo.mods.shift) flags |= shift_flag;
    if (combo.mods.ctrl) flags |= 1 << 18;
    if (combo.mods.alt) flags |= option_flag;
    if (combo.mods.super) flags |= 1 << 20;
    try stroke(key.code, flags, &.{});
}

fn whole(v: f64) i32 {
    return @intFromFloat(std.math.clamp(v, -20000, 20000));
}

pub fn call(arena: Allocator, req: desktop.Request, json: *desktop.Answer) Failure!void {
    const Action = enum { scene, trusted, screen, mouse, open_url, click, double_click, right_click, middle_click, move, drag, scroll, type, key };
    const action = std.meta.stringToEnum(Action, req.action) orelse return error.Unsupported;
    switch (action) {
        .click, .double_click, .right_click, .middle_click, .move, .drag, .scroll, .type, .key => try makeReady(arena),
        else => {},
    }
    switch (action) {
        .scene => try scene(arena, req, json),
        .trusted => try field(json, "trusted", c.AXIsProcessTrusted() != 0),
        .screen => {
            const b = c.CGDisplayBounds(c.CGMainDisplayID());
            try field(json, "x", b.at.x);
            try field(json, "y", b.at.y);
            try field(json, "w", b.size.w);
            try field(json, "h", b.size.h);
        },
        .mouse => {
            const ev = c.CGEventCreate(null) orelse return error.Refused;
            defer c.CFRelease(ev);
            const at = c.CGEventGetLocation(ev);
            try field(json, "x", at.x);
            try field(json, "y", at.y);
        },
        .open_url => {
            if (!desktop.webAddress(req.url)) return error.BadRequest;
            const url = c.CFURLCreateWithBytes(null, req.url.ptr, @intCast(req.url.len), utf8, null) orelse return error.BadRequest;
            defer c.CFRelease(url);
            if (c.LSOpenCFURLRef(url, null) != 0) return error.Refused;
        },
        .click, .double_click, .right_click, .middle_click => {
            if (action == .click) if (req.handle) |h| if (press(h)) return field(json, "pressed", true);
            const at: Point = .{ .x = req.x orelse return error.BadRequest, .y = req.y orelse return error.BadRequest };
            const down: u32, const button: u32 = switch (action) {
                .right_click => .{ 3, 1 },
                .middle_click => .{ 25, 2 },
                else => .{ 1, 0 },
            };
            try Mouse.post(5, at, 0, 0);
            for (1..@as(usize, if (action == .double_click) 3 else 2)) |n| {
                try Mouse.post(down, at, button, @intCast(n));
                try Mouse.post(down + 1, at, button, @intCast(n));
            }
        },
        .move => try Mouse.post(5, .{ .x = req.x orelse return error.BadRequest, .y = req.y orelse return error.BadRequest }, 0, 0),
        .drag => {
            const a: Point = .{ .x = req.x orelse return error.BadRequest, .y = req.y orelse return error.BadRequest };
            const b: Point = .{ .x = req.to_x orelse return error.BadRequest, .y = req.to_y orelse return error.BadRequest };
            try Mouse.post(1, a, 0, 1);
            // Never leaves the button down.
            defer Mouse.post(2, b, 0, 1) catch {};
            for (1..13) |i| {
                const t = @as(f64, @floatFromInt(i)) / 12;
                try Mouse.post(6, .{ .x = a.x + (b.x - a.x) * t, .y = a.y + (b.y - a.y) * t }, 0, 1);
                _ = c.usleep(8000);
            }
        },
        .scroll => {
            const ev = c.CGEventCreateScrollWheelEvent2(source(), 0, 2, whole(req.dy), whole(req.dx), 0) orelse return error.Refused;
            defer c.CFRelease(ev);
            c.CGEventPost(0, ev);
        },
        .type => if (req.text.len == 0) return error.BadRequest else try typeText(req.text),
        .key => try pressKey(req.combo),
    }
}

test "shortcuts use the key of the layout in use" {
    const list = struct {
        extern "c" fn TISCreateInputSourceList(?Ref, u8) ?Ref;
        extern "c" const kTISPropertyInputSourceID: Ref;
    };
    const all = list.TISCreateInputSourceList(null, 1) orelse return error.SkipZigTest;
    defer c.CFRelease(all);
    var checked: usize = 0;
    var buf: [128]u8 = undefined;
    for (0..@intCast(c.CFArrayGetCount(all))) |i| {
        const input = c.CFArrayGetValueAtIndex(all, @intCast(i)).?;
        var fixed = std.heap.FixedBufferAllocator.init(&buf);
        const id = try copyText(fixed.allocator(), c.TISGetInputSourceProperty(input, list.kTISPropertyInputSourceID), 100);
        const data = c.TISGetInputSourceProperty(input, c.kTISPropertyUnicodeKeyLayoutData) orelse continue;
        const layout = c.CFDataGetBytePtr(data) orelse continue;
        const want: struct { u16, u16, u64 } = if (std.mem.eql(u8, id, "com.apple.keylayout.US")) .{ 0, 18, 0 } else if (std.mem.eql(u8, id, "com.apple.keylayout.French")) .{ 12, 18, shift_flag } else continue;
        try std.testing.expectEqual(want[0], inLayout(layout, 'a').?.code);
        try std.testing.expectEqual(Found{ .code = want[1], .flags = want[2] }, inLayout(layout, '1').?);
        checked += 1;
    }
    if (checked < 2) return error.SkipZigTest;
}
