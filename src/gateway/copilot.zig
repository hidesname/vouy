//! GitHub Copilot as a custom model connection. Copilot serves each model on
//! only some of its endpoints, and its Auto mode picks the model on the
//! server, so a request for `auto` needs a real model and the token of the
//! Auto session that chose it. The wire facts follow GitHub's own client
//! (microsoft/vscode, extensions/copilot, `autoV2Fetcher.ts`,
//! `automodeService.ts` and `chatEndpoint.ts`).
const std = @import("std");
const build_options = @import("build_options");
const definitions = @import("../core/config/configured_provider.zig");
const streams = @import("../core/agent/stream_provider.zig");
const types = @import("../core/shared/types.zig");
const io = @import("../core/shared/io.zig");
const secret = @import("../core/auth/secret.zig");
const debug_trace = @import("../core/shared/debug_trace.zig");
const text_utils = @import("../core/shared/text_utils.zig");
const transport = @import("configured_transport.zig");
const Allocator = std.mem.Allocator;

pub const auto_model = "auto";
const session_token_header = "Copilot-Session-Token";
/// A session is replaced this long before it ends, so a long reply cannot outlive it.
const expiry_margin_s: i64 = 5 * 60;
const auto_timeout_ms: i64 = 5_000;
const models_timeout_ms: i64 = 10_000;
const max_prompt_bytes: usize = 16 * 1024;
const max_sessions: usize = 32;
const max_listed: usize = 256;

/// Whether `definition` talks to Copilot itself, on GitHub's own host.
pub fn serves(definition: *const definitions.Definition) bool {
    if (comptime build_options.libvouy) return false;
    if (definition.auth != .command) return false;
    const uri = std.Uri.parse(definition.base_url) catch return false;
    if (!std.ascii.eqlIgnoreCase(uri.scheme, "https")) return false;
    const component = uri.host orelse return false;
    const host = switch (component) {
        .raw, .percent_encoded => |bytes| bytes,
    };
    return std.ascii.eqlIgnoreCase(host, "githubcopilot.com") or std.ascii.endsWithIgnoreCase(host, ".githubcopilot.com");
}

/// Where one request goes. Free with `deinit`, which wipes the session token.
pub const Route = struct {
    /// The connection with the protocol and address the model needs.
    definition: definitions.Definition,
    model: []u8,
    base_url: ?[]u8 = null,
    headers: [3]transport.ExtraHeader = undefined,
    header_count: usize = 0,
    session_token: ?[]u8 = null,

    pub fn added(self: *const Route) []const transport.ExtraHeader {
        return self.headers[0..self.header_count];
    }

    fn add(self: *Route, name: []const u8, value: []u8) void {
        self.headers[self.header_count] = .{ .name = name, .value = value };
        self.header_count += 1;
    }

    pub fn deinit(self: *Route, alloc: Allocator) void {
        alloc.free(self.model);
        if (self.base_url) |url| alloc.free(url);
        if (self.session_token) |token| secret.zeroAndFree(alloc, token);
        self.* = undefined;
    }
};

const Session = struct {
    key: [32]u8,
    model: []u8,
    token: []u8,
    protocol: definitions.Protocol,
    vision: bool,
    expires_at_s: i64,

    fn free(self: *Session, alloc: Allocator) void {
        alloc.free(self.model);
        secret.zeroAndFree(alloc, self.token);
        self.* = undefined;
    }
};

const Listed = struct { id: []u8, protocol: definitions.Protocol };
const Listing = struct { binding: [32]u8, models: []Listed };

/// Process-wide, allocated with `std.heap.c_allocator`. No request runs under the lock.
var mutex: std.Io.Mutex = .init;
var sessions: [max_sessions]?Session = @splat(null);
var next_session: usize = 0;
var listing: ?Listing = null;

fn nowSeconds() i64 {
    return std.math.cast(i64, @divFloor(std.Io.Clock.real.now(io.getIo()).nanoseconds, std.time.ns_per_s)) orelse std.math.maxInt(i64);
}

fn sessionKey(definition: *const definitions.Definition, session_id: ?[]const u8) [32]u8 {
    var hash = std.crypto.hash.sha2.Sha256.init(.{});
    hash.update(&definition.binding_identity());
    hash.update(session_id orelse "");
    return hash.finalResult();
}

pub const Ask = struct {
    model: []const u8,
    session_id: ?[]const u8 = null,
    messages: []const types.ChatMessage = &.{},
    starts_user_turn: bool = false,
    cancel: *std.atomic.Value(bool),
    deadline: ?std.Io.Clock.Timestamp = null,
};

pub fn askOf(request: streams.ModelRequest) Ask {
    return .{
        .model = request.model,
        .session_id = request.session_id,
        .messages = request.messages,
        .starts_user_turn = request.starts_user_turn,
        .cancel = request.cancel_flag,
        .deadline = request.deadline,
    };
}

/// Finds the model, endpoint and headers for one request. A lookup that fails
/// leaves the request as it was, so the server's own refusal reaches the person.
pub fn route(alloc: Allocator, definition: *const definitions.Definition, ask: Ask) !Route {
    const images = hasImage(ask.messages);
    var found: Route = undefined;
    if (std.mem.eql(u8, ask.model, auto_model)) {
        found = try autoRoute(alloc, definition, ask, images);
    } else {
        const protocol = try listedProtocol(alloc, definition, ask) orelse definition.protocol;
        found = try routeTo(alloc, definition, ask.model, protocol);
    }
    // Copilot bills a request the person started, not the agent's own steps.
    found.add("X-Initiator", @constCast(if (ask.starts_user_turn) "user" else "agent"));
    if (images) found.add("Copilot-Vision-Request", @constCast("true"));
    return found;
}

fn hasImage(messages: []const types.ChatMessage) bool {
    for (messages) |message| if (message.images.len > 0) return true;
    return false;
}

fn routeTo(alloc: Allocator, definition: *const definitions.Definition, model: []const u8, protocol: definitions.Protocol) Allocator.Error!Route {
    var found: Route = .{ .definition = definition.*, .model = try alloc.dupe(u8, model) };
    errdefer alloc.free(found.model);
    // The helper's token and saved replay stay bound to the connection the settings name.
    found.definition.bound_as = definition.binding_identity();
    found.definition.protocol = protocol;
    if (protocol == .@"anthropic-messages" and !std.mem.endsWith(u8, definition.base_url, "/v1")) {
        found.base_url = try std.mem.concat(alloc, u8, &.{ definition.base_url, "/v1" });
        found.definition.base_url = found.base_url.?;
    }
    return found;
}

fn autoRoute(alloc: Allocator, definition: *const definitions.Definition, ask: Ask, images: bool) !Route {
    const key = sessionKey(definition, ask.session_id);
    if (try heldRoute(alloc, definition, key, images)) |held| return held;
    if (try openSession(alloc, definition, ask, key, images)) {
        if (try heldRoute(alloc, definition, key, false)) |opened| return opened;
    }
    const body = try call(alloc, definition, ask, "/models", null, models_timeout_ms) orelse
        return routeTo(alloc, definition, ask.model, definition.protocol);
    defer secret.zeroAndFree(alloc, body);
    var parsed = try parse(alloc, body) orelse return routeTo(alloc, definition, ask.model, definition.protocol);
    defer parsed.deinit();
    const pick = includedModel(parsed.value) orelse return routeTo(alloc, definition, ask.model, definition.protocol);
    debug_trace.logf("gateway", "event=copilot_auto_fallback model={s}", .{pick.id});
    return routeTo(alloc, definition, pick.id, pick.protocol);
}

fn heldRoute(alloc: Allocator, definition: *const definitions.Definition, key: [32]u8, images: bool) !?Route {
    mutex.lockUncancelable(io.getIo());
    defer mutex.unlock(io.getIo());
    const now = nowSeconds();
    for (&sessions) |*slot| {
        const held = if (slot.*) |*value| value else continue;
        if (!std.mem.eql(u8, &held.key, &key)) continue;
        if (held.expires_at_s - expiry_margin_s <= now or (images and !held.vision)) return null;
        var found = try routeTo(alloc, definition, held.model, held.protocol);
        errdefer found.deinit(alloc);
        found.session_token = try alloc.dupe(u8, held.token);
        found.add(session_token_header, found.session_token.?);
        return found;
    }
    return null;
}

/// Asks Copilot to choose, with the current call first and the older one next.
fn openSession(alloc: Allocator, definition: *const definitions.Definition, ask: Ask, key: [32]u8, images: bool) !bool {
    if (try autoBody(alloc, ask.messages, images)) |body| {
        defer alloc.free(body);
        if (try call(alloc, definition, ask, "/auto", body, auto_timeout_ms)) |reply| {
            defer secret.zeroAndFree(alloc, reply);
            if (try keepSession(alloc, definition, ask, key, reply)) return true;
        }
    }
    const reply = try call(alloc, definition, ask, "/models/session", "{\"auto_mode\":{\"model_hints\":[\"auto\"]}}", auto_timeout_ms) orelse return false;
    defer secret.zeroAndFree(alloc, reply);
    return keepSession(alloc, definition, ask, key, reply);
}

/// The newest message the person wrote, which is what Copilot routes on.
fn autoBody(alloc: Allocator, messages: []const types.ChatMessage, images: bool) Allocator.Error!?[]u8 {
    var index = messages.len;
    const prompt = while (index > 0) {
        index -= 1;
        if (messages[index].role != .user) continue;
        const text = std.mem.trim(u8, messages[index].content orelse continue, " \t\r\n");
        if (text.len > 0) break text;
    } else return null;
    var out: std.Io.Writer.Allocating = .init(alloc);
    defer out.deinit();
    out.writer.writeAll("{\"tier\":\"balance\",\"prompt\":") catch return error.OutOfMemory;
    text_utils.writeJsonCompact(text_utils.utf8PrefixByBytes(prompt, max_prompt_bytes), &out.writer) catch return error.OutOfMemory;
    if (images) out.writer.writeAll(",\"has_image\":true") catch return error.OutOfMemory;
    out.writer.writeByte('}') catch return error.OutOfMemory;
    return try out.toOwnedSlice();
}

const Chosen = struct { model: []const u8, token: []const u8, protocol: ?definitions.Protocol, vision: ?bool, expires_at_s: i64 };

/// Reads either reply: `/auto` sends the model's details, `/models/session` only its id.
fn chosenIn(value: std.json.Value) ?Chosen {
    const token = string(field(value, "session_token")) orelse return null;
    if (token.len == 0 or token.len > 16 * 1024) return null;
    for (token) |byte| if (byte <= 0x20 or byte >= 0x7f) return null;
    const selected = field(value, "selected_model") orelse return null;
    const id = string(selected) orelse string(field(selected, "id")) orelse return null;
    definitions.validate_model_id(id) catch return null;
    const expires = field(value, "expires_at") orelse return null;
    if (expires != .integer) return null;
    const detailed = selected == .object;
    return .{
        .model = id,
        .token = token,
        .protocol = if (detailed and field(selected, "supported_endpoints") != null) protocolOf(selected) else null,
        .vision = if (detailed) truth(field(field(field(selected, "capabilities"), "supports"), "vision")) else null,
        .expires_at_s = expires.integer,
    };
}

fn keepSession(alloc: Allocator, definition: *const definitions.Definition, ask: Ask, key: [32]u8, reply: []const u8) !bool {
    var parsed = try parse(alloc, reply) orelse return false;
    defer parsed.deinit();
    const chosen = chosenIn(parsed.value) orelse return false;
    var named = ask;
    named.model = chosen.model;
    const protocol = chosen.protocol orelse (try listedProtocol(alloc, definition, named)) orelse definition.protocol;
    debug_trace.logf("gateway", "event=copilot_auto model={s} protocol={t}", .{ chosen.model, protocol });
    const heap = std.heap.c_allocator;
    const model = try heap.dupe(u8, chosen.model);
    errdefer heap.free(model);
    const token = try heap.dupe(u8, chosen.token);
    const session: Session = .{ .key = key, .model = model, .token = token, .protocol = protocol, .vision = chosen.vision orelse true, .expires_at_s = chosen.expires_at_s };
    mutex.lockUncancelable(io.getIo());
    defer mutex.unlock(io.getIo());
    dropLocked(key);
    const slot = &sessions[next_session];
    next_session = (next_session + 1) % max_sessions;
    if (slot.*) |*old| old.free(heap);
    slot.* = session;
    return true;
}

fn dropLocked(key: [32]u8) void {
    for (&sessions) |*slot| {
        const held = if (slot.*) |*value| value else continue;
        if (!std.mem.eql(u8, &held.key, &key)) continue;
        held.free(std.heap.c_allocator);
        slot.* = null;
    }
}

/// Forgets the Auto session of a request the server refused, so a resend chooses again.
pub fn refused(definition: *const definitions.Definition, ask: Ask, status: ?std.http.Status) void {
    if (!std.mem.eql(u8, ask.model, auto_model)) return;
    const code = @backingInt(status orelse return);
    if (code < 400 or code >= 500 or code == 429) return;
    mutex.lockUncancelable(io.getIo());
    defer mutex.unlock(io.getIo());
    dropLocked(sessionKey(definition, ask.session_id));
}

/// The protocol Copilot serves `ask.model` on, from its model list, read once per connection.
fn listedProtocol(alloc: Allocator, definition: *const definitions.Definition, ask: Ask) !?definitions.Protocol {
    const binding = definition.binding_identity();
    if (heldProtocol(binding, ask.model)) |known| return known.protocol;
    const body = try call(alloc, definition, ask, "/models", null, models_timeout_ms) orelse return null;
    defer secret.zeroAndFree(alloc, body);
    var parsed = try parse(alloc, body) orelse return null;
    defer parsed.deinit();
    const models = try listedModels(std.heap.c_allocator, parsed.value) orelse return null;
    {
        mutex.lockUncancelable(io.getIo());
        defer mutex.unlock(io.getIo());
        if (listing) |old| freeListed(std.heap.c_allocator, old.models);
        listing = .{ .binding = binding, .models = models };
    }
    return if (heldProtocol(binding, ask.model)) |known| known.protocol else null;
}

/// Null when no list is held; a protocol of null when the list does not name the model.
fn heldProtocol(binding: [32]u8, model: []const u8) ?struct { protocol: ?definitions.Protocol } {
    mutex.lockUncancelable(io.getIo());
    defer mutex.unlock(io.getIo());
    const held = listing orelse return null;
    if (!std.mem.eql(u8, &held.binding, &binding)) return null;
    for (held.models) |entry| if (std.mem.eql(u8, entry.id, model)) return .{ .protocol = entry.protocol };
    return .{ .protocol = null };
}

fn listedModels(alloc: Allocator, value: std.json.Value) Allocator.Error!?[]Listed {
    const data = field(value, "data") orelse return null;
    if (data != .array) return null;
    var models: std.ArrayList(Listed) = .empty;
    errdefer {
        for (models.items) |entry| alloc.free(entry.id);
        models.deinit(alloc);
    }
    for (data.array.items) |entry| {
        if (models.items.len == max_listed) break;
        const id = string(field(entry, "id")) orelse continue;
        const protocol = protocolOf(entry) orelse continue;
        const owned = try alloc.dupe(u8, id);
        errdefer alloc.free(owned);
        try models.append(alloc, .{ .id = owned, .protocol = protocol });
    }
    return try models.toOwnedSlice(alloc);
}

fn freeListed(alloc: Allocator, models: []Listed) void {
    for (models) |entry| alloc.free(entry.id);
    alloc.free(models);
}

/// Chat Completions when the model has it, or when the list does not say.
fn protocolOf(entry: std.json.Value) ?definitions.Protocol {
    const listed = field(entry, "supported_endpoints") orelse return .@"openai-chat-completions";
    if (listed != .array) return .@"openai-chat-completions";
    var responses = false;
    var messages = false;
    for (listed.array.items) |item| {
        const path = string(item) orelse continue;
        if (std.mem.eql(u8, path, "/chat/completions")) return .@"openai-chat-completions";
        if (std.mem.eql(u8, path, "/responses")) responses = true;
        if (std.mem.eql(u8, path, "/v1/messages")) messages = true;
    }
    if (responses) return .@"openai-responses";
    return if (messages) .@"anthropic-messages" else null;
}

const Pick = struct { id: []const u8, protocol: definitions.Protocol };

/// The model to use when Auto is out of reach: the account's default among the
/// ones GitHub lets it pick, else one that costs nothing and has no plan limit.
/// `is_chat_fallback` is not used: GitHub sets it on models it then refuses.
fn includedModel(value: std.json.Value) ?Pick {
    const data = field(value, "data") orelse return null;
    if (data != .array) return null;
    var pickable: ?Pick = null;
    var free: ?Pick = null;
    for (data.array.items) |entry| {
        const id = string(field(entry, "id")) orelse continue;
        const capabilities = field(entry, "capabilities");
        if (!std.mem.eql(u8, string(field(capabilities, "type")) orelse "", "chat")) continue;
        if (!(truth(field(field(capabilities, "supports"), "tool_calls")) orelse false)) continue;
        const protocol = protocolOf(entry) orelse continue;
        const policy = string(field(field(entry, "policy"), "state"));
        const enabled = if (policy) |state| std.mem.eql(u8, state, "enabled") else false;
        const found: Pick = .{ .id = id, .protocol = protocol };
        if (truth(field(entry, "model_picker_enabled")) orelse false) {
            if (policy != null and !enabled) continue;
            if (truth(field(entry, "is_chat_default")) orelse false) return found;
            if (pickable == null) pickable = found;
        } else if (enabled and free == null and costsNothing(field(entry, "billing"))) {
            free = found;
        }
    }
    return pickable orelse free;
}

fn costsNothing(billing: ?std.json.Value) bool {
    if (field(billing, "restricted_to")) |plans| if (plans != .array or plans.array.items.len > 0) return false;
    if (isZero(field(billing, "multiplier"))) return true;
    const prices = field(billing, "token_prices");
    return isZero(field(prices, "input_price")) and isZero(field(prices, "output_price"));
}

fn isZero(value: ?std.json.Value) bool {
    return switch (value orelse return false) {
        .integer => |number| number == 0,
        .float => |number| number == 0,
        else => false,
    };
}

fn field(value: ?std.json.Value, name: []const u8) ?std.json.Value {
    const present = value orelse return null;
    if (present != .object) return null;
    const found = present.object.get(name) orelse return null;
    return if (found == .null) null else found;
}

fn string(value: ?std.json.Value) ?[]const u8 {
    const present = value orelse return null;
    return if (present == .string) present.string else null;
}

fn truth(value: ?std.json.Value) ?bool {
    const present = value orelse return null;
    return if (present == .bool) present.bool else null;
}

fn parse(alloc: Allocator, body: []const u8) Allocator.Error!?std.json.Parsed(std.json.Value) {
    return std.json.parseFromSlice(std.json.Value, alloc, body, .{}) catch |err| switch (err) {
        error.OutOfMemory => return error.OutOfMemory,
        else => return null,
    };
}

/// A successful reply's body, owned, or null for any failure but a cancel.
fn call(alloc: Allocator, definition: *const definitions.Definition, ask: Ask, path: []const u8, payload: ?[]const u8, timeout_ms: i64) !?[]u8 {
    if (ask.cancel.load(.seq_cst)) return error.Cancelled;
    const own = std.Io.Clock.Timestamp.fromNow(io.getIo(), .{ .clock = .awake, .raw = .fromMilliseconds(timeout_ms) });
    const deadline = if (ask.deadline) |given| if (std.Io.Clock.Timestamp.compare(given, .lt, own)) given else own else own;
    var reply = transport.callJson(alloc, definition, ask.cancel, deadline, path, payload) catch |err| switch (err) {
        error.OutOfMemory => return error.OutOfMemory,
        error.Cancelled => return error.Cancelled,
        else => {
            debug_trace.logf("gateway", "event=copilot_call_failed path={s} err={s}", .{ path, @errorName(err) });
            return null;
        },
    };
    if (reply.status == .ok) return reply.body;
    debug_trace.logf("gateway", "event=copilot_call_refused path={s} status={d}", .{ path, @backingInt(reply.status) });
    reply.deinit(alloc);
    return null;
}

fn testDefinition(url: []const u8) definitions.Definition {
    return .{ .id = "copilot", .protocol = .@"openai-chat-completions", .base_url = url, .auth = .{ .command = &.{"vouy"} } };
}

test "only GitHub's own hosts are Copilot" {
    for ([_][]const u8{ "https://api.githubcopilot.com", "https://api.individual.githubcopilot.com" }) |url| {
        try std.testing.expect(serves(&testDefinition(url)));
    }
    for ([_][]const u8{ "http://api.githubcopilot.com", "https://githubcopilot.com.example.org", "https://evilgithubcopilot.com", "https://api.example.org" }) |url| {
        try std.testing.expect(!serves(&testDefinition(url)));
    }
}

test "a model goes to the endpoint Copilot lists for it" {
    const alloc = std.testing.allocator;
    var parsed = (try parse(alloc,
        \\{"data":[{"id":"chat"},{"id":"both","supported_endpoints":["/v1/messages","/chat/completions"]},
        \\{"id":"resp","supported_endpoints":["/responses","ws:/responses"]},{"id":"msgs","supported_endpoints":["/v1/messages"]},
        \\{"id":"other","supported_endpoints":["/v1/decisions"]}]}
    )).?;
    defer parsed.deinit();
    const models = (try listedModels(alloc, parsed.value)).?;
    defer freeListed(alloc, models);
    try std.testing.expectEqual(@as(usize, 4), models.len);
    const want = [_]definitions.Protocol{ .@"openai-chat-completions", .@"openai-chat-completions", .@"openai-responses", .@"anthropic-messages" };
    for (want, models) |protocol, entry| try std.testing.expectEqual(protocol, entry.protocol);
}

test "a routed connection keeps its identity and reaches the model's own path" {
    const alloc = std.testing.allocator;
    const definition = testDefinition("https://api.githubcopilot.com");
    var found = try routeTo(alloc, &definition, "claude", .@"anthropic-messages");
    defer found.deinit(alloc);
    const url = try found.definition.request_url(alloc);
    defer alloc.free(url);
    try std.testing.expectEqualStrings("https://api.githubcopilot.com/v1/messages", url);
    try std.testing.expectEqual(definition.binding_identity(), found.definition.binding_identity());
}

test "both Auto replies name the model and its session" {
    const alloc = std.testing.allocator;
    var current = (try parse(alloc,
        \\{"session_token":"t","expires_at":9,"selected_model":{"id":"m","supported_endpoints":["/responses"],"capabilities":{"supports":{"vision":false}}}}
    )).?;
    defer current.deinit();
    const chosen = chosenIn(current.value).?;
    try std.testing.expectEqualStrings("m", chosen.model);
    try std.testing.expectEqual(definitions.Protocol.@"openai-responses", chosen.protocol.?);
    try std.testing.expectEqual(false, chosen.vision.?);
    var older = (try parse(alloc, "{\"session_token\":\"t\",\"expires_at\":9,\"selected_model\":\"m\",\"available_models\":[\"m\"]}")).?;
    defer older.deinit();
    try std.testing.expect(chosenIn(older.value).?.protocol == null);
    var broken = (try parse(alloc, "{\"session_token\":\"a b\",\"expires_at\":9,\"selected_model\":\"m\"}")).?;
    defer broken.deinit();
    try std.testing.expect(chosenIn(broken.value) == null);
}

test "without Auto only a model the plan includes is picked" {
    const alloc = std.testing.allocator;
    // The shape a student account gets: nothing to pick, and a fallback flag on a model it cannot use.
    const student =
        \\{"data":[{"id":"default","is_chat_default":true,"policy":{"state":"disabled"},"supported_endpoints":["/responses"],"capabilities":{"type":"chat","supports":{"tool_calls":true}}},
        \\{"id":"fallback","is_chat_fallback":true,"billing":{"restricted_to":["edu"],"token_prices":{"input_price":1,"output_price":1}},"capabilities":{"type":"chat","supports":{"tool_calls":true}}},
        \\{"id":"paid","policy":{"state":"enabled"},"billing":{"token_prices":{"input_price":1,"output_price":1}},"capabilities":{"type":"chat","supports":{"tool_calls":true}}},
        \\{"id":"included","policy":{"state":"enabled"},"billing":{"token_prices":{"input_price":0,"output_price":0}},"capabilities":{"type":"chat","supports":{"tool_calls":true}}}]}
    ;
    var parsed = (try parse(alloc, student)).?;
    defer parsed.deinit();
    try std.testing.expectEqualStrings("included", includedModel(parsed.value).?.id);
    var paid = (try parse(alloc,
        \\{"data":[{"id":"first","model_picker_enabled":true,"capabilities":{"type":"chat","supports":{"tool_calls":true}}},
        \\{"id":"usual","model_picker_enabled":true,"is_chat_default":true,"policy":{"state":"enabled"},"capabilities":{"type":"chat","supports":{"tool_calls":true}}}]}
    )).?;
    defer paid.deinit();
    try std.testing.expectEqualStrings("usual", includedModel(paid.value).?.id);
}

test "Auto is asked about the person's newest message" {
    const alloc = std.testing.allocator;
    const messages = [_]types.ChatMessage{ .{ .role = .user, .content = "old" }, .{ .role = .user, .content = " fix \"it\" " }, .{ .role = .assistant, .content = "ok" } };
    const body = (try autoBody(alloc, &messages, true)).?;
    defer alloc.free(body);
    try std.testing.expectEqualStrings("{\"tier\":\"balance\",\"prompt\":\"fix \\\"it\\\"\",\"has_image\":true}", body);
    try std.testing.expect(try autoBody(alloc, &.{}, false) == null);
}
