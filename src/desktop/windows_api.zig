//! The Windows functions and COM tables the driver uses, declared by hand.
//! Table places follow uiautomationclient.h and shobjidl.h. Only the entries in
//! use have a type; the gaps before them are counted and checked below.

const std = @import("std");
const input = @import("windows_input.zig");

pub const HANDLE = *anyopaque;
pub const HWND = *opaque {};
pub const HDC = *opaque {};
pub const HRESULT = i32;
pub const BOOL = i32;
pub const POINT = extern struct { x: i32, y: i32 };
pub const RECT = extern struct { left: i32, top: i32, right: i32, bottom: i32 };
pub const WideZ = [*:0]const u16;
pub const wide = std.unicode.utf8ToUtf16LeStringLiteral;

pub const infinite: u32 = 0xFFFFFFFF;

pub extern "kernel32" fn CreateThread(security: ?*anyopaque, stack: usize, start: *const fn (?*anyopaque) callconv(.winapi) u32, arg: ?*anyopaque, flags: u32, id: ?*u32) callconv(.winapi) ?HANDLE;
pub extern "kernel32" fn CreateEventW(security: ?*anyopaque, manual: BOOL, set: BOOL, name: ?WideZ) callconv(.winapi) ?HANDLE;
pub extern "kernel32" fn SetEvent(event: HANDLE) callconv(.winapi) BOOL;
pub extern "kernel32" fn ResetEvent(event: HANDLE) callconv(.winapi) BOOL;
pub extern "kernel32" fn WaitForSingleObject(handle: HANDLE, ms: u32) callconv(.winapi) u32;
pub extern "kernel32" fn CloseHandle(handle: HANDLE) callconv(.winapi) BOOL;
pub extern "kernel32" fn Sleep(ms: u32) callconv(.winapi) void;
pub extern "kernel32" fn GetTickCount64() callconv(.winapi) u64;
pub extern "kernel32" fn QueryPerformanceCounter(out: *i64) callconv(.winapi) BOOL;
pub extern "kernel32" fn QueryPerformanceFrequency(out: *i64) callconv(.winapi) BOOL;
pub extern "kernel32" fn AcquireSRWLockExclusive(lock: *?*anyopaque) callconv(.winapi) void;
pub extern "kernel32" fn ReleaseSRWLockExclusive(lock: *?*anyopaque) callconv(.winapi) void;
pub extern "kernel32" fn GetCurrentProcess() callconv(.winapi) HANDLE;
pub extern "kernel32" fn GetCurrentProcessId() callconv(.winapi) u32;
pub extern "kernel32" fn OpenProcess(access: u32, inherit: BOOL, pid: u32) callconv(.winapi) ?HANDLE;
pub extern "kernel32" fn QueryFullProcessImageNameW(process: HANDLE, flags: u32, name: [*]u16, len: *u32) callconv(.winapi) BOOL;
pub extern "kernel32" fn GetModuleHandleW(name: ?WideZ) callconv(.winapi) ?HANDLE;
pub extern "kernel32" fn FindStringOrdinal(flags: u32, text: [*]const u16, text_len: i32, part: [*]const u16, part_len: i32, any_case: BOOL) callconv(.winapi) i32;

pub extern "advapi32" fn OpenProcessToken(process: HANDLE, access: u32, token: *HANDLE) callconv(.winapi) BOOL;
pub extern "advapi32" fn GetTokenInformation(token: HANDLE, class: u32, out: *anyopaque, len: u32, used: *u32) callconv(.winapi) BOOL;
pub extern "advapi32" fn GetSidSubAuthorityCount(sid: *anyopaque) callconv(.winapi) *u8;
pub extern "advapi32" fn GetSidSubAuthority(sid: *anyopaque, i: u32) callconv(.winapi) *u32;

pub extern "user32" fn SendInput(n: u32, inputs: [*]const input.Input, size: i32) callconv(.winapi) u32;
pub extern "user32" fn GetAsyncKeyState(vk: i32) callconv(.winapi) i16;
pub extern "user32" fn GetKeyboardLayout(thread: u32) callconv(.winapi) ?HANDLE;
pub extern "user32" fn VkKeyScanExW(char: u16, layout: ?HANDLE) callconv(.winapi) i16;
pub extern "user32" fn MapVirtualKeyExW(code: u32, kind: u32, layout: ?HANDLE) callconv(.winapi) u32;
pub extern "user32" fn GetSystemMetrics(index: i32) callconv(.winapi) i32;
pub extern "user32" fn GetCursorPos(out: *POINT) callconv(.winapi) BOOL;
pub extern "user32" fn SetThreadDpiAwarenessContext(context: ?HANDLE) callconv(.winapi) ?HANDLE;
pub extern "user32" fn SystemParametersInfoW(action: u32, param: u32, out: ?*anyopaque, flags: u32) callconv(.winapi) BOOL;
pub extern "user32" fn GetForegroundWindow() callconv(.winapi) ?HWND;
pub extern "user32" fn SetForegroundWindow(w: HWND) callconv(.winapi) BOOL;
pub extern "user32" fn EnumWindows(each: *const fn (HWND, isize) callconv(.winapi) BOOL, arg: isize) callconv(.winapi) BOOL;
pub extern "user32" fn IsWindow(w: HWND) callconv(.winapi) BOOL;
pub extern "user32" fn IsWindowVisible(w: HWND) callconv(.winapi) BOOL;
pub extern "user32" fn IsIconic(w: HWND) callconv(.winapi) BOOL;
pub extern "user32" fn InternalGetWindowText(w: HWND, out: [*]u16, len: i32) callconv(.winapi) i32;
pub extern "user32" fn GetWindowRect(w: HWND, out: *RECT) callconv(.winapi) BOOL;
pub extern "user32" fn GetWindowThreadProcessId(w: HWND, pid: ?*u32) callconv(.winapi) u32;
pub extern "user32" fn WindowFromPoint(p: POINT) callconv(.winapi) ?HWND;
pub extern "user32" fn GetAncestor(w: HWND, kind: u32) callconv(.winapi) ?HWND;
pub extern "user32" fn ShowWindowAsync(w: HWND, how: i32) callconv(.winapi) BOOL;
pub extern "user32" fn ShowWindow(w: HWND, how: i32) callconv(.winapi) BOOL;
pub extern "user32" fn PostMessageW(w: HWND, msg: u32, wp: usize, lp: isize) callconv(.winapi) BOOL;
pub extern "user32" fn SendMessageTimeoutW(w: HWND, msg: u32, wp: usize, lp: isize, flags: u32, ms: u32, result: ?*usize) callconv(.winapi) isize;
pub extern "user32" fn MonitorFromPoint(p: POINT, flags: u32) callconv(.winapi) ?HANDLE;
pub extern "user32" fn GetMonitorInfoW(monitor: HANDLE, out: *MONITORINFO) callconv(.winapi) BOOL;
pub extern "user32" fn RegisterClassExW(class: *const WNDCLASSEXW) callconv(.winapi) u16;
pub extern "user32" fn CreateWindowExW(ex: u32, class: WideZ, title: WideZ, style: u32, x: i32, y: i32, w: i32, h: i32, parent: ?HWND, menu: ?HANDLE, instance: ?HANDLE, param: ?*anyopaque) callconv(.winapi) ?HWND;
pub extern "user32" fn DefWindowProcW(w: HWND, msg: u32, wp: usize, lp: isize) callconv(.winapi) isize;
pub extern "user32" fn PeekMessageW(out: *MSG, w: ?HWND, first: u32, last: u32, remove: u32) callconv(.winapi) BOOL;
pub extern "user32" fn DispatchMessageW(msg: *const MSG) callconv(.winapi) isize;
pub extern "user32" fn MsgWaitForMultipleObjectsEx(n: u32, handles: ?[*]const HANDLE, ms: u32, mask: u32, flags: u32) callconv(.winapi) u32;
pub extern "user32" fn SetWindowDisplayAffinity(w: HWND, affinity: u32) callconv(.winapi) BOOL;
pub extern "user32" fn SetWindowPos(w: HWND, after: isize, x: i32, y: i32, cx: i32, cy: i32, flags: u32) callconv(.winapi) BOOL;
pub extern "user32" fn UpdateLayeredWindow(w: HWND, screen: ?HDC, at: ?*const POINT, size: ?*const POINT, from: ?HDC, from_at: ?*const POINT, key: u32, blend: ?*const BLENDFUNCTION, flags: u32) callconv(.winapi) BOOL;
pub extern "user32" fn DrawTextW(dc: HDC, text: [*]const u16, len: i32, rect: *RECT, format: u32) callconv(.winapi) i32;

pub extern "gdi32" fn CreateCompatibleDC(dc: ?HDC) callconv(.winapi) ?HDC;
pub extern "gdi32" fn DeleteDC(dc: HDC) callconv(.winapi) BOOL;
pub extern "gdi32" fn CreateDIBSection(dc: ?HDC, info: *const BITMAPINFOHEADER, usage: u32, bits: *?[*]u32, section: ?HANDLE, offset: u32) callconv(.winapi) ?HANDLE;
pub extern "gdi32" fn SelectObject(dc: HDC, object: HANDLE) callconv(.winapi) ?HANDLE;
pub extern "gdi32" fn DeleteObject(object: HANDLE) callconv(.winapi) BOOL;
pub extern "gdi32" fn CreateFontW(h: i32, w: i32, esc: i32, orient: i32, weight: i32, italic: u32, underline: u32, strike: u32, charset: u32, precision: u32, clip: u32, quality: u32, pitch: u32, face: WideZ) callconv(.winapi) ?HANDLE;
pub extern "gdi32" fn SetTextColor(dc: HDC, color: u32) callconv(.winapi) u32;
pub extern "gdi32" fn SetBkMode(dc: HDC, mode: i32) callconv(.winapi) i32;
pub extern "gdi32" fn GdiFlush() callconv(.winapi) BOOL;

pub extern "dwmapi" fn DwmFlush() callconv(.winapi) HRESULT;
pub extern "dwmapi" fn DwmGetWindowAttribute(w: HWND, attribute: u32, out: *anyopaque, size: u32) callconv(.winapi) HRESULT;
pub extern "shcore" fn GetDpiForMonitor(monitor: HANDLE, kind: i32, x: *u32, y: *u32) callconv(.winapi) HRESULT;

pub extern "ole32" fn CoInitializeEx(reserved: ?*anyopaque, how: u32) callconv(.winapi) HRESULT;
pub extern "ole32" fn CoUninitialize() callconv(.winapi) void;
pub extern "ole32" fn CoCreateInstance(class: *const GUID, outer: ?*anyopaque, context: u32, iid: *const GUID, out: *?*anyopaque) callconv(.winapi) HRESULT;
pub extern "ole32" fn CoTaskMemFree(p: ?*anyopaque) callconv(.winapi) void;
pub extern "oleaut32" fn SysFreeString(s: ?[*]u16) callconv(.winapi) void;
pub extern "oleaut32" fn SysStringLen(s: ?[*]u16) callconv(.winapi) u32;
pub extern "oleaut32" fn VariantClear(v: *VARIANT) callconv(.winapi) HRESULT;
pub extern "shell32" fn SHGetKnownFolderItem(folder: *const GUID, flags: u32, token: ?HANDLE, iid: *const GUID, out: *?*anyopaque) callconv(.winapi) HRESULT;
pub extern "shell32" fn ShellExecuteExW(info: *SHELLEXECUTEINFOW) callconv(.winapi) BOOL;

pub const MONITORINFO = extern struct { size: u32 = @sizeOf(MONITORINFO), monitor: RECT = undefined, work: RECT = undefined, flags: u32 = 0 };
pub const MSG = extern struct { w: ?HWND, msg: u32, wp: usize, lp: isize, time: u32, at: POINT, private: u32 };
pub const WNDCLASSEXW = extern struct {
    size: u32 = @sizeOf(WNDCLASSEXW),
    style: u32 = 0,
    proc: *const fn (HWND, u32, usize, isize) callconv(.winapi) isize,
    class_extra: i32 = 0,
    window_extra: i32 = 0,
    instance: ?HANDLE,
    icon: ?HANDLE = null,
    cursor: ?HANDLE = null,
    background: ?HANDLE = null,
    menu: ?WideZ = null,
    name: WideZ,
    small_icon: ?HANDLE = null,
};
pub const BLENDFUNCTION = extern struct { op: u8 = 0, flags: u8 = 0, alpha: u8 = 255, format: u8 = 1 };
pub const BITMAPINFOHEADER = extern struct {
    size: u32 = @sizeOf(BITMAPINFOHEADER),
    width: i32,
    /// Below 0 means the first row is the top one.
    height: i32,
    planes: u16 = 1,
    bits: u16 = 32,
    compression: u32 = 0,
    image_size: u32 = 0,
    x_per_meter: i32 = 0,
    y_per_meter: i32 = 0,
    used: u32 = 0,
    important: u32 = 0,
};
pub const SHELLEXECUTEINFOW = extern struct {
    size: u32 = @sizeOf(SHELLEXECUTEINFOW),
    mask: u32,
    window: ?HWND = null,
    verb: ?WideZ = null,
    file: WideZ,
    parameters: ?WideZ = null,
    directory: ?WideZ = null,
    show: i32 = 1,
    instance: ?HANDLE = null,
    id_list: ?*anyopaque = null,
    class: ?WideZ = null,
    class_key: ?HANDLE = null,
    hot_key: u32 = 0,
    icon: ?HANDLE = null,
    process: ?HANDLE = null,
};
pub const GUID = extern struct { a: u32, b: u16, c: u16, d: [8]u8 };

/// Reads 8-4-4-4-12 hex digits.
pub fn guid(comptime text: *const [36]u8) GUID {
    comptime {
        var hex: [32]u8 = undefined;
        var n: usize = 0;
        for (text) |c| if (c != '-') {
            hex[n] = c;
            n += 1;
        };
        const all = std.fmt.parseInt(u128, &hex, 16) catch unreachable;
        var out: GUID = .{ .a = @truncate(all >> 96), .b = @truncate(all >> 80), .c = @truncate(all >> 64), .d = undefined };
        for (&out.d, 0..) |*byte, i| byte.* = @truncate(all >> (56 - 8 * i));
        return out;
    }
}

pub const VARIANT = extern struct {
    kind: u16 = 0,
    reserved: [3]u16 = .{ 0, 0, 0 },
    data: extern union { int: i32, truth: i16, string: ?[*]u16, whole: [2]usize } = .{ .whole = .{ 0, 0 } },

    pub const is_int = 3;
    pub const is_string = 8;
    pub const is_bool = 11;
};

const Gap = *const anyopaque;

fn Refs(comptime Self: type) type {
    return extern struct {
        query: *const fn (*Self, *const GUID, *?*anyopaque) callconv(.winapi) HRESULT,
        add: *const fn (*Self) callconv(.winapi) u32,
        release: *const fn (*Self) callconv(.winapi) u32,
    };
}

/// Every COM object ends the same way.
pub fn release(object: anytype) void {
    _ = object.t.refs.release(object);
}

pub const Automation = extern struct {
    t: *const Table,

    pub const class8 = guid("e22ad333-b25f-460c-83d0-0581107395c9");
    pub const class = guid("ff48dba4-60ef-4201-aa87-54103eef594e");
    pub const iid = guid("30cbe57d-d9d0-452a-ab13-7ac5ac4825ee");
    pub const iid2 = guid("34723aff-0c9d-49d0-9896-7ab52df8cd8a");

    pub const Table = extern struct {
        refs: Refs(Automation),
        gap3: [3]Gap,
        ElementFromHandle: *const fn (*Automation, HWND, *?*Element) callconv(.winapi) HRESULT,
        gap7: [13]Gap,
        CreateCacheRequest: *const fn (*Automation, *?*CacheRequest) callconv(.winapi) HRESULT,
        gap21: [2]Gap,
        CreatePropertyCondition: *const fn (*Automation, i32, VARIANT, *?*Condition) callconv(.winapi) HRESULT,
        gap24: [1]Gap,
        CreateAndCondition: *const fn (*Automation, *Condition, *Condition, *?*Condition) callconv(.winapi) HRESULT,
        gap26: [4]Gap,
        CreateOrConditionFromNativeArray: *const fn (*Automation, [*]const *Condition, i32, *?*Condition) callconv(.winapi) HRESULT,
        gap31: [27]Gap,
        // From here on only in IUIAutomation2.
        gap58: [3]Gap,
        put_ConnectionTimeout: *const fn (*Automation, u32) callconv(.winapi) HRESULT,
        gap62: [1]Gap,
        put_TransactionTimeout: *const fn (*Automation, u32) callconv(.winapi) HRESULT,
    };
};

pub const Condition = extern struct { t: *const extern struct { refs: Refs(Condition) } };

pub const CacheRequest = extern struct {
    t: *const Table,
    pub const Table = extern struct {
        refs: Refs(CacheRequest),
        AddProperty: *const fn (*CacheRequest, i32) callconv(.winapi) HRESULT,
        AddPattern: *const fn (*CacheRequest, i32) callconv(.winapi) HRESULT,
    };
};

pub const ElementArray = extern struct {
    t: *const Table,
    pub const Table = extern struct {
        refs: Refs(ElementArray),
        get_Length: *const fn (*ElementArray, *i32) callconv(.winapi) HRESULT,
        GetElement: *const fn (*ElementArray, i32, *?*Element) callconv(.winapi) HRESULT,
    };
};

pub const Element = extern struct {
    t: *const Table,
    pub const Table = extern struct {
        refs: Refs(Element),
        gap3: [5]Gap,
        FindAllBuildCache: *const fn (*Element, i32, *Condition, *CacheRequest, *?*ElementArray) callconv(.winapi) HRESULT,
        BuildUpdatedCache: *const fn (*Element, *CacheRequest, *?*Element) callconv(.winapi) HRESULT,
        gap10: [2]Gap,
        GetCachedPropertyValue: *const fn (*Element, i32, *VARIANT) callconv(.winapi) HRESULT,
        gap13: [4]Gap,
        GetCachedPattern: *const fn (*Element, i32, *?*Invoke) callconv(.winapi) HRESULT,
        gap18: [35]Gap,
        get_CachedControlType: *const fn (*Element, *i32) callconv(.winapi) HRESULT,
        gap54: [1]Gap,
        get_CachedName: *const fn (*Element, *?[*]u16) callconv(.winapi) HRESULT,
        gap56: [2]Gap,
        get_CachedHasKeyboardFocus: *const fn (*Element, *BOOL) callconv(.winapi) HRESULT,
        gap59: [1]Gap,
        get_CachedIsEnabled: *const fn (*Element, *BOOL) callconv(.winapi) HRESULT,
        gap61: [6]Gap,
        get_CachedIsPassword: *const fn (*Element, *BOOL) callconv(.winapi) HRESULT,
        gap68: [2]Gap,
        get_CachedIsOffscreen: *const fn (*Element, *BOOL) callconv(.winapi) HRESULT,
        gap71: [4]Gap,
        get_CachedBoundingRectangle: *const fn (*Element, *RECT) callconv(.winapi) HRESULT,
    };
};

/// GetCachedPattern hands out an IUnknown. It must be asked for this one.
pub const Invoke = extern struct {
    t: *const Table,
    pub const iid = guid("fb377fbe-8ea6-46d5-9c73-6499642d3059");
    pub const Table = extern struct {
        refs: Refs(Invoke),
        Invoke: *const fn (*Invoke) callconv(.winapi) HRESULT,
    };
};

pub const ShellItem = extern struct {
    t: *const Table,
    pub const iid = guid("43826d1e-e718-42ee-bc55-a1e261c37bfe");
    pub const Table = extern struct {
        refs: Refs(ShellItem),
        BindToHandler: *const fn (*ShellItem, ?*anyopaque, *const GUID, *const GUID, *?*anyopaque) callconv(.winapi) HRESULT,
        gap4: [1]Gap,
        GetDisplayName: *const fn (*ShellItem, u32, *?[*:0]u16) callconv(.winapi) HRESULT,
    };
};

pub const ShellItems = extern struct {
    t: *const Table,
    pub const iid = guid("70629033-e363-4a28-a567-0db78006e6d7");
    pub const Table = extern struct {
        refs: Refs(ShellItems),
        Next: *const fn (*ShellItems, u32, *?*ShellItem, *u32) callconv(.winapi) HRESULT,
    };
};

pub const apps_folder = guid("1e87508d-89c2-42f0-8a7e-645a0f50ca58");
pub const enum_items = guid("94f60519-2850-4924-aa5a-d15e84868039");

/// The place of every table entry in use.
pub const places = .{
    .{ Automation.Table, "ElementFromHandle", 6 },
    .{ Automation.Table, "CreateCacheRequest", 20 },
    .{ Automation.Table, "CreatePropertyCondition", 23 },
    .{ Automation.Table, "CreateAndCondition", 25 },
    .{ Automation.Table, "CreateOrConditionFromNativeArray", 30 },
    .{ Automation.Table, "put_ConnectionTimeout", 61 },
    .{ Automation.Table, "put_TransactionTimeout", 63 },
    .{ CacheRequest.Table, "AddProperty", 3 },
    .{ CacheRequest.Table, "AddPattern", 4 },
    .{ ElementArray.Table, "get_Length", 3 },
    .{ ElementArray.Table, "GetElement", 4 },
    .{ Element.Table, "FindAllBuildCache", 8 },
    .{ Element.Table, "BuildUpdatedCache", 9 },
    .{ Element.Table, "GetCachedPropertyValue", 12 },
    .{ Element.Table, "GetCachedPattern", 17 },
    .{ Element.Table, "get_CachedControlType", 53 },
    .{ Element.Table, "get_CachedName", 55 },
    .{ Element.Table, "get_CachedHasKeyboardFocus", 58 },
    .{ Element.Table, "get_CachedIsEnabled", 60 },
    .{ Element.Table, "get_CachedIsPassword", 67 },
    .{ Element.Table, "get_CachedIsOffscreen", 70 },
    .{ Element.Table, "get_CachedBoundingRectangle", 75 },
    .{ Invoke.Table, "Invoke", 3 },
    .{ ShellItem.Table, "BindToHandler", 3 },
    .{ ShellItem.Table, "GetDisplayName", 5 },
    .{ ShellItems.Table, "Next", 3 },
};

comptime {
    for (places) |p| std.debug.assert(@offsetOf(p[0], p[1]) == p[2] * @sizeOf(usize));
    if (@sizeOf(usize) == 8) {
        std.debug.assert(@sizeOf(VARIANT) == 24);
        std.debug.assert(@sizeOf(SHELLEXECUTEINFOW) == 112);
        std.debug.assert(@sizeOf(WNDCLASSEXW) == 80);
        std.debug.assert(@sizeOf(MSG) == 48);
    }
    std.debug.assert(@sizeOf(BITMAPINFOHEADER) == 40);
    std.debug.assert(@sizeOf(MONITORINFO) == 40);
}

pub const Lock = struct {
    raw: ?*anyopaque = null,

    pub fn take(l: *Lock) void {
        AcquireSRWLockExclusive(&l.raw);
    }
    pub fn give(l: *Lock) void {
        ReleaseSRWLockExclusive(&l.raw);
    }
};

/// Every place is a real pixel of the screen it is on, whatever its scaling.
pub fn realPixels() ?HANDLE {
    // DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2
    return SetThreadDpiAwarenessContext(@ptrFromInt(@as(usize, @bitCast(@as(isize, -4)))));
}

/// A thread that does one job at a time. A job that hangs keeps its own memory,
/// so the caller can leave it behind.
pub fn Worker(comptime Job: type, comptime run: fn (*Job) void) type {
    return struct {
        const Self = @This();

        job: Job = .{},
        wake: ?HANDLE = null,
        idle: ?HANDLE = null,
        running: bool = false,

        /// The job to fill in, or null while the last one hangs.
        pub fn begin(self: *Self, ms: u32) ?*Job {
            if (self.wake == null) self.wake = CreateEventW(null, 0, 0, null);
            if (self.idle == null) self.idle = CreateEventW(null, 1, 1, null);
            if (self.wake == null or self.idle == null) return null;
            if (!self.running) {
                const thread = CreateThread(null, 1 << 20, body, self, 0x10000, null) orelse return null;
                _ = CloseHandle(thread);
                self.running = true;
            }
            return if (WaitForSingleObject(self.idle.?, ms) == 0) &self.job else null;
        }

        /// Runs the job. False when it takes longer than `ms`.
        pub fn finish(self: *Self, ms: u32) bool {
            _ = ResetEvent(self.idle.?);
            _ = SetEvent(self.wake.?);
            return WaitForSingleObject(self.idle.?, ms) == 0;
        }

        fn body(arg: ?*anyopaque) callconv(.winapi) u32 {
            const self: *Self = @ptrCast(@alignCast(arg.?));
            _ = realPixels();
            while (WaitForSingleObject(self.wake.?, infinite) == 0) {
                run(&self.job);
                _ = SetEvent(self.idle.?);
            }
            return 0;
        }
    };
}
