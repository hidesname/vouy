const std = @import("std");
const desktop = @import("desktop.zig");

pub fn call(_: std.mem.Allocator, _: desktop.Request, _: *desktop.Answer) desktop.Failure!void {
    return error.Unsupported;
}
