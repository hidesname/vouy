# Vouy Complete Guide

Vouy is a native AI coding and task workspace by Woozlit. It combines a GPU-accelerated Rust desktop application (built with GPUI 0.3.0) and an embedded Zig 0.17.1 agent engine and CLI inside a single executable, with no Electron or web wrapper.

This guide documents Vouy from architecture and harness internals to every built-in tool, desktop workflow, CLI command, remote server endpoint, and Bun-only build and release command. Every detail reflects the actual codebase in this repository (Desktop App `0.1.3`, Zig Core Engine `0.0.20`, licensed under AGPL-3.0).

---

## Table of Contents

1. [What Vouy Is & Architecture Overview](#1-what-vouy-is--architecture-overview)
2. [Core Harness & Agent Intelligence](#2-core-harness--agent-intelligence)
3. [Built-in Tools & Platform Capabilities](#3-built-in-tools--platform-capabilities)
4. [Desktop Workspace Walkthrough (0 to End)](#4-desktop-workspace-walkthrough-0-to-end)
5. [CLI Reference, Environment Variables & Remote Server](#5-cli-reference-environment-variables--remote-server)
6. [How to Build, Test, Install & Release (Bun-Only)](#6-how-to-build-test-install--release-bun-only)

---

## 1. What Vouy Is & Architecture Overview

### Single-Binary Native Architecture

Vouy ships as one executable containing both the desktop interface and the full CLI/agent engine:

```text
+-----------------------------------------------------------------------+
|                       Vouy Single Executable                          |
|  +-------------------------------+   +-----------------------------+  |
|  |   Rust Desktop App (app/)     |   |   Zig Core Engine (src/)    |  |
|  |   GPUI 0.3.0 (Metal / Vulkan  |   |   Static lib: libvouy_app   |  |
|  |   / DirectX 11) + rusqlite    |   |   C entry: vouy_entry()     |  |
|  +---------------+---------------+   +--------------+--------------+  |
|                  |                                  ^                 |
|                  |  spawns `<self> acp` (stdio)     |                 |
|                  +------- ACP JSON-RPC 2.0 ---------+                 |
+-----------------------------------------------------------------------+
```

- **Rust Desktop Layer (`app/`, v0.1.3):** Built on `gpui 0.3.0` and `gpui_platform 0.3.0` (Metal on macOS, Vulkan/Wayland/X11 on Linux, DirectX on Windows). On macOS, `app/build.rs` also compiles static Swift bridges (`apple/preview.swift`, `apple/glide_hud.swift`, and macOS 26+ `apple/fm.swift`) into `libvouypreview.a` and `libvouyfm.a`.
- **Embedded Zig Core (`src/`, v0.0.20):** `app/build.rs` invokes `zig build app-lib` to compile `src/app_entry.zig` into static library `libvouy_app` and links it directly into `vouy-app`.
- **Unified Entry Dispatch (`app/src/main.rs`, `app/src/core_engine.rs`):**
  1. `core_engine::normalize_args` handles `--gui` (used by Linux AppImage `AppRun` so launching without arguments opens the desktop UI).
  2. Rust-specific subcommands (`copilot-token`, `kimi-token`, `provider-key`, `login openrouter`, `import`, `memory`, `remote-serve`) run directly in Rust.
  3. `core_engine::run_if_requested_with` checks whether arguments request the GUI (no args, `--gui`, or macOS `-psn_*`/`-NS*` flags when not invoked as `vouy`).
  4. Otherwise, `tides::run_if_requested` handles `tides serve` and `tides run`, and all remaining CLI invocations enter Zig via `vouy_entry(argc, argv)`.

### ACP JSON-RPC 2.0 Bridge

When running tasks in the desktop app, `app/src/engine.rs` spawns the current executable (or `$VOUY_BIN` when overridden for testing) with `acp` and speaks newline-delimited JSON-RPC 2.0 over stdin/stdout (`protocolVersion: 1`, `src/acp/server.zig`):

- **Standard ACP Methods:** `initialize`, `$/cancel_request`, `session/new`, `session/load`, `session/resume`, `session/close`, `session/list`, `session/remove`, `session/prompt`, `session/cancel`, `session/set_config_option`, `session/set_mode`, `mcp/message`.
- **Vouy Extensions (`_vouy/*`):** `_vouy/session/history` (non-blocking paged history), `_vouy/tides` (CRUD and lifecycle for scheduled Tides), `_vouy/session/rename`.
- **Embedded Kernel Methods (`libvouy/*`):** `libvouy/new`, `libvouy/checkpoint`, `libvouy/restore`, `libvouy/steer`, `libvouy/withdraw`, `libvouy/handoff`, `libvouy/yield`, `libvouy/follow_up`, `libvouy/snapshot`, `libvouy/journal_open`, `libvouy/journal_images`.
- **Host Tool Registration:** During `initialize`, the desktop app advertises its native host tools under `clientCapabilities.libvouy.tools`. When the model invokes one, the Zig engine sends a `libvouy/tool_call` request back to the desktop process, which executes it and returns the result.
- **Streaming Notifications:** The engine streams `session/update` notifications (`user_message_chunk`, `agent_message_chunk`, `agent_thought_chunk`, `tool_call`, `tool_call_update`, `available_commands_update`, `config_option_update`, `session_info_update`, `usage_update`, `notice`), plus interactive `session/request_permission` and `elicitation/create` requests.

### SQLite Store & `~/.vouy` State Layout

Desktop state combines a WAL-mode SQLite database with structured files under `~/.vouy` (or `$VOUY_HOME`):

**SQLite Database (`~/.vouy/vouy.db`, `app/src/db.rs`, `schema_version = 3`):**
Configured with `busy_timeout = 5s`, `PRAGMA journal_mode=WAL`, `PRAGMA synchronous=NORMAL`, `PRAGMA foreign_keys=ON`, and an in-memory `RwLock` read cache:

| Table | Columns | Purpose |
| --- | --- | --- |
| `schema_version` | `version` | Migration tracker (v2 auto-migrates legacy `app.json`; v3 adds `memories`) |
| `prefs` | `key` (PK), `value` (JSON) | All app preferences (theme, effort, locale, toggles, remote control, models) |
| `projects` | `path` (PK), `icon`, `color`, `pinned`, `last_used` | Sidebar project metadata and pinning |
| `threads` | `id` (PK), `cwd`, `title`, `updated` (+ `threads_cwd` index) | Cached thread list per workspace |
| `drafts` | `cwd` (PK), `text`, `updated` | Unsent composer drafts per folder |
| `memories` | `id` (PK), `scope`, `project_path`, `category`, `content`, `tags`, `enabled`, `created_ms`, `updated_ms` | Global and project-scoped persistent memories |

**Key Files & Directories under `~/.vouy/`:**

| Path | Mode / Format | Contents |
| --- | --- | --- |
| `settings.json` | JSON (auto-backed up to `backups/`) | Providers, active models, `auto_compact_percent`, engine settings |
| `keys.json` | `0600` JSON | On-device API keys and OAuth tokens (shared between CLI and desktop) |
| `desktop.json` | `0600` JSON | Network proxy configuration (`url`, `noProxy`) |
| `remote.json` | `0600` JSON | Remote server password hash/salt, passkey hashes, saved remote instances |
| `sessions/v2/` | `index.jsonl` + `<id>/log.jsonl` | Castagnoli CRC-32C-verified session transcripts (including imported sessions) |
| `crew.json`, `crew/` | JSON | Crew AI teammate profiles, per-bot chat histories, interrupted-run checkpoints |
| `folios/<scope>/` | JSON | Versioned interactive Folios per thread/workspace |
| `tides/`, `tides.lock`, `tides.log` | JSON / lock / log | Scheduled Tide definitions, daemon lockfile, runner output |
| `skills/`, `agents/`, `AGENTS.md`, `hooks.json` | Markdown / JSON | Installed skills, subagent profiles, global rules, lifecycle hooks |
| `crashes/`, `updates/`, `cache/` | Logs / archives / temp | Local panic crash reports, verified updates, screenshot/preview caches |

### Bun-Only Build & Release Tooling

All top-level and desktop build, install, evaluation, and release workflows use Bun (`package.json`, `app/package.json`, `scripts/build.ts`, `scripts/release.ts`, `app/scripts/build.ts`, `tests/evals/package.json`). Never use `npm`, `yarn`, or `pnpm` for project workflows.

---

## 2. Core Harness & Agent Intelligence

Vouy's agent runtime lives in `src/core/agent/runtime/` and is engineered for fast turn latency, cache stability, safe multi-step autonomy, and graceful recovery from network or model failures.

### Adaptive Turn Router (`src/core/agent/runtime/turn_router.zig`)

Every incoming prompt passes through the turn router before building the model request:

- **Turn Modes (`TurnMode`):** Classifies each root turn into `.trivial_chat` or `.standard`.
- **Effort Tiers (`EffortTier`):** Parses effort values case-insensitively into `.low` (`none`/`minimal`/`low`/`instant`), `.medium` (`medium`/`med`/`balanced`), `.high`, `.extra` (`extra`/`xhigh`/`extra_high`/`extra-high`), `.max`, `.ultracode` (`ultracode`/`ultra`/`swarm`), or `.auto`.
- **Fixed Overhead Token Cache (`FixedRequestTokenCache`):** Fingerprints `(route, instructions, tool_count)` with Wyhash so the orchestrator avoids re-serializing empty-message overhead measurements on unchanged steps.
- **Read-Only Tool Cache (`ReadOnlyToolCache`):** Defined and unit-tested in `turn_router.zig` (up to 64 Wyhash-keyed entries for `read_file`, `glob_files`, `grep_files` with automatic invalidation on mutating tools). Note: this cache is currently implemented and tested in `turn_router.zig`, not yet wired into `orchestrator.zig`.

### 6-Level Effort Slider & Backend Orchestration

Vouy exposes six explicit effort levels across both the desktop UI (`app/src/ui/effort_slider.rs`) and the Zig core (`turn_router.zig`, `model_capabilities.zig`):

| Level | Wire Value | Provider Fallback Ladder | Verification | Orchestration | Runtime Guidance Focus |
| --- | --- | --- | --- | --- | --- |
| **Low** | `low` | `low`, `minimal`, `none`, `medium` | No | No | Top speed, minimal thinking, batch independent calls, no redundant reads |
| **Medium** *(Recommended)* | `medium` | `medium`, `auto`, `low`, `high` | No | No | Fast balanced execution, batch calls, short thinking on routine steps, verify once |
| **High** | `high` | `high`, `medium`, `xhigh`, `max` | Yes | No | Decisive execution, minimal round trips, focused build/test verification |
| **Extra** | `extra` | `xhigh`, `extra`, `high`, `max`, `medium` | Yes | Yes | Plan once into proportional phases, parallelize reads/searches, verify with builds/tests |
| **Max** | `max` | `max`, `xhigh`, `high`, `medium` | Yes | Yes | Plan once, end-to-end execution, automatic error recovery, verify before finishing |
| **Ultracode** | `ultracode` | `max`, `xhigh`, `high`, `medium` | Yes | Yes | Autonomous engineering mode, decompose once, parallelize via subagents/`crew_delegate`, full verification |

Key implementation details:
- **Decoupled from Provider Limits:** The desktop app sends `session/set_config_option` with `configId: "vouy_effort"`. In `src/acp/server.zig`, `vouy_effort` accepts all six tiers regardless of the selected model's advertised reasoning ladder. When a model does not advertise native reasoning effort (or only supports a subset), Vouy maps the wire parameter down via `resolve_provider_effort` / `effectiveEffortIn` while still applying Vouy's backend guidance, verification, and orchestration rules.
- **Provider Wire Mapping:**
  - **AI Gateway (`woozlit_protocol.zig`):** Top-level `"reasoning": "<label>"` (plus message-level updates on GPT-6+).
  - **OpenAI Codex (`openai_codex.zig`) & xAI Grok (`xai_grok.zig`):** `"reasoning": {"effort": "<label>", "summary": "auto"}` (Codex maps `"minimal"` to `"low"`).
  - **Google Gemini (`google_gemini.zig`):** Maps via `thinkingLevel(model_id, effort)` to `thinking_level`.
  - **Configured Anthropic / Chat Completions:** Emits declared `effort_fields` when configured on the provider.

### Effort Anchoring (`src/core/agent/runtime/effort_anchor.zig`)

On OpenAI GPT-6 and newer models (`first_gpt_effort_updates = 6.0`), changing the top-level `reasoning` request field invalidates the prompt cache and drops prior reasoning. Vouy avoids this through effort anchoring:

1. Every request keeps the session's initial effort (`sessionAnchor`) in the top-level `reasoning` field.
2. When the user changes effort mid-session, Vouy injects an empty system message (without a cache breakpoint) right before the new user turn:
   ```json
   {"role":"system","content":"","providerOptions":{"openai":{"reasoningEffortUpdate":"<effort>"}}}
   ```
3. Provider-side compaction blocks preserve `reasoning_anchor` in metadata; Vouy's own summary compaction resets the anchor. If a provider rejects effort-update messages, `request_recovery.zig` automatically retries once with `no_effort_updates = true`.

### Prompt Caching & Cache Warming

Vouy maximizes prompt-cache hit rates across providers (`orchestrator.zig`, `woozlit_protocol.zig`, `cache_warming.zig`, `cache_warmer.zig`):

- **Stable Prefix Breakpoints:** The orchestrator places `.cache_breakpoint = true` on the final message of `stable_prefix`. Context notes (`<vouy-context-update>`) never receive cache markers, and the per-conversation `ToolboxMenu` stays frozen once sent so tool schemas remain byte-exact across turns and compactions.
- **Provider-Specific Markers (`woozlit_model_policy.cacheMarkers`):**
  - `anthropic/*`: `"providerOptions":{"anthropic":{"cacheControl":{"type":"ephemeral"}}}`
  - `openai/gpt-5.6+`: `"providerOptions":{"openai":{"promptCacheBreakpoint":{"mode":"explicit"}}}`
  - `amazon/nova-micro`, `nova-lite`, `nova-pro`, `nova-2-lite`: `"providerOptions":{"bedrock":{"cachePoint":{"type":"default"}}}`
  - Plus gateway-level `"gateway":{"caching":"auto"}` whenever `VOUY_PROMPT_CACHING` is active (default `true`).
- **Anthropic Cache Warmer (`cache_warming.zig`, `cache_warmer.zig`):**
  - Activates only for `anthropic/*` models using direct-credential gateway requests with prompt caching enabled, excluding budget-only thinking models (which might spend thousands of reasoning tokens on a 1-token ping).
  - Claude's ephemeral cache TTL is 5 minutes (`300,000 ms`). The warmer schedules pings every **4.5 minutes** (`270,000 ms`) up to a **30-minute cap** (6 pings max, last at 27 min).
  - Each ping rewrites only top-level `maxOutputTokens` to `1` so the serialized prefix stays byte-identical.
  - If the machine wakes late (past `due + 15s`), the warmer stops instead of triggering a full cache-write charge. If a ping reports a cache miss (`cache_read_tokens == 0` or `cache_write_tokens > cache_read_tokens`), warming stops immediately.
  - Controlled via Settings (**Agent & Runtime**) or `VOUY_CACHE_WARMING` (default `true`).

### Trivial Conversational Fast-Path

When a user sends a simple greeting or acknowledgment on a fresh root conversation (`classifyTurn` in `turn_router.zig`), Vouy skips heavy workspace prompt overhead:

- **Eligibility:** Root agent only, no prior tool history, no attached images or files, not a resumed session, prompt length `<= 80` bytes, no code/path symbols (`/ \ \` { } [ ] ( ) $ = < > @ # | ; \n`), and matches an exact greeting list (`hi`, `hey`, `hello`, `yo`, `hola`, `bonjour`, `salam`, `gm`, `thanks`, `ok`, `bye`, etc.) or a `<= 48`-char greeting prefix with zero engineering/task keywords.
- **Fast-Path Behavior:**
  - Replaces the full system prompt, `AGENTS.md`, and runtime context with a ~270-byte `trivial_system_prompt`.
  - Clears advertised tools (`tool_choice = .none`).
  - Caps output at `512` tokens (`trivial_max_output_tokens`).
  - Disables prompt caching and cache warming for that turn.
  - When effort is `.auto`, picks the lowest supported effort (`none`, `minimal`, or `low`).
- Controlled via Settings (**Compact greeting context**) or `VOUY_TRIVIAL_FAST_PATH` (default `true`).

### Parallel Tool Execution (`src/core/agent/runtime/parallel_execution.zig`)

When a model emits multiple tool calls in a single response, `leadingParallelGroup` groups the leading contiguous prefix for concurrent execution:

1. **`.read_only` group:** Batches consecutive `read_file`, `read_tool_result`, `glob_files`, `grep_files`, `web_fetch`, and `web_search` calls. Stops at the first mutating tool.
2. **`.subagent` group:** Batches consecutive `subagent` calls targeting distinct agent names (calls to the same subagent remain serialized to preserve message ordering).
3. **`.host` group:** Batches up to `16` concurrent host tool calls flagged with `host_concurrent == true` (disabled on single-threaded/WASM builds), fenced by any writer.

Each call runs on its own `std.Thread` with an isolated `ArenaAllocator`, streaming completions back to the UI immediately as each finishes.

### Atomic Multi-Edit `edit_file` & `replace_all`

Implemented in `src/tools/filesystem/edit_file.zig` and `src/core/tooling/file_mutation.zig`:

- **Two Calling Modes:**
  - Single edit: `{ path, old_string, new_string, replace_all? }`
  - Atomic batch edit: `{ path, edits: [ { old_string, new_string, replace_all? }, ... ] }` (1 to 64 edits per call; 4 MiB content cap).
- **Exact Byte Matching (No Blind Fuzzy Edits):** Rejects identical `old_string == new_string`. Includes one targeted unescape fallback (`&lt;` back to `<` if carried tool output was copied). When `replace_all` is `false`, requires exactly 1 occurrence; when `true`, replaces all non-overlapping matches left-to-right.
- **Smart Line-Numbered Failure Hints:** When permitted to read the file, a not-found error runs `closestLines` (indentation-trimmed window matching) and quotes the closest actual lines with 1-based line numbers; a non-unique error lists up to 5 occurrence line numbers and quotes up to 3 snippets with 2 lines of preceding context.
- **Atomic All-or-Nothing Commit & TOCTOU Protection:** Batch edits chain sequentially in memory; if any edit fails, zero bytes are written to disk. On commit, Vouy verifies canonical path/inode proofs for every parent directory and target file, stages content into `.vouy-stage-<32-hex>` in the same directory (`resolve_beneath = true`), calls `sync()`, re-verifies preimage hash and directory identities, claims a single-use atomic `CommitClaim`, and atomically renames the staged file into place.

### Context Compaction (`src/core/compactor/`)

- **Triggers:** Automatic when estimated request tokens hit `auto_compact_percent` (default **65%**, configurable 10% to 80% in Settings or `VOUY_AUTO_COMPACT_PERCENT`) of usable input (`context_window - requestOutputTokens`), manual `/compact`, provider context-overflow errors, or bound reasoning refold checks.
- **Windowing (`window.zig`):** Aims to shrink usage to 20% of usable input while preserving up to 4 newest turns untouched (up to 40% of compacted room). Can split mid-turn when needed.
- **Two Compaction Paths:**
  1. **Provider On-Demand Compaction:** Used on Claude 4.6+ (`anthropic.compaction: {type: "summarize"}`) and GPT-6+ (`openai.compactionTrigger: true`), producing an opaque `ProviderBlock` that preserves `reasoning_anchor` and `runtime_context`.
  2. **Vouy Structured Ledger Compaction:** Preserves user messages and final assistant replies verbatim, summarizes intermediate tool work into lint-verified `Turn N` / `In between:` notes and compact `T<n>:` lines (<= 15 words), and saves structured `M<n>` (turns), `T<n>` (tool calls), and `L<n>` (folded compactions) records searchable via `read_tool_result`.

### Checkpointing, Recovery & Zero Artificial Step Caps

- **Binary Checkpoints (`checkpoint.zig`):** `FXCP` format (v1 to v4, 44-byte header with SHA-256 payload digest, 4 MiB max, up to 1024 turns) supporting raw binary images, host image references, and context/effort notes.
- **Zero Artificial Step Caps (`agent_steps.zig`, `turn_router.zig`):** `default_max_agent_steps` is `0`, which `allowsStep` treats as **unlimited** across every effort level. If a user explicitly sets a finite `VOUY_MAX_AGENT_STEPS` limit, higher effort tiers raise the floor (`High >= 48`, `Extra >= 72`, `Max >= 112`, `Ultracode >= 180`).
- **Request Recovery (`recovery.zig`, `request_recovery.zig`):**
  - Exponential backoff `[1s, 2s, 4s, 8s, 16s, 30s]` with 80% to 100% deterministic jitter; offline schedule `[1s, 2s, 5s]`.
  - Escalates after 3 consecutive same-kind failures (for example, dropping Fast mode).
  - Handles 3 immediate resends on `content_filter`, guards against 3 consecutive abrupt process crashes (`crash_loop_after = 3`), and polls for renewed sign-in credentials for up to 3 minutes.
  - Interactive sessions retry transient errors until resolved or cancelled by the user; headless `vouy ask` uses a 5-minute (`300s`) retry budget from the first failure.
- **Delivery-Aware Resend Strategy (`resend_strategy.zig`):** Distinguishes `definitely_unsent` from `possibly_sent` and pairs it with tool execution evidence (`.none`, `.proven_unexecuted`, `.confirmed`, `.repeatable`, `.uncertain`) to avoid duplicating side effects or losing confirmed results.
- **Output-Limit Continuation (`output_limit.zig`):** Handles truncated replies cleanly: executes any complete tool calls (valid JSON with a subsequent call started), transparently continues cut prose (up to 2 consecutive continuations), raises unset output limits up to `min(65,536, context_window / 8)`, retries with `low` effort when available, and detects dropped tool calls on Gemini/Gateway responses.
- **Mid-Turn Steering (`execution_memory.zig`):** Allows users or parent agents to steer an active turn live, wrapping injected messages in `<user_steering>` or `<parent_agent_steering>` envelopes and replaying them deterministically on session resume.

---

## 3. Built-in Tools & Platform Capabilities

Vouy combines **15 native Zig engine tools** (`src/builtins/tools.zig`) with up to **15 Rust desktop host tools** registered over ACP (`app/src/engine.rs`, `app/src/app.rs`).

### Part A: Zig Engine Built-in Tools

#### 1. Filesystem Tools (`src/tools/filesystem/`)

| Tool | Approval | Parameters & Behavior |
| --- | --- | --- |
| `read_file` | None | `path` (required), `start_line` (1-based), `line_count` (cap `2000`). Reads numbered text lines (256 KB per result; freshness tracked up to 10 MB) or loads images directly (PNG, JPEG, GIF, WebP with PNG downscaling). |
| `glob_files` | None | `pattern` (required, e.g. `**/*.rs`), `path` (optional dir), `mode` (`matches` \| `count`). Fast workspace file matching. |
| `grep_files` | None | `pattern` (required literal text, not regex), `path`, `include` (glob), `case_insensitive`, `mode` (`matches` \| `files_with_matches` \| `count`), `context_lines` (cap `5`), `head_limit`, `offset`. |
| `write_file` | Required | `path`, `content`. Creates or atomically replaces a file with complete content. |
| `edit_file` | Required | `path` + single edit (`old_string`, `new_string`, `replace_all?`) OR atomic batch (`edits`: 1 to 64 objects). Exact matching with line-numbered failure hints and TOCTOU-safe staging. |

#### 2. Execution & Monitoring (`src/tools/shell/`, `src/tools/monitor/`)

- **`shell`** (approval required):
  - `action: "run"`: `command` (required), `cwd`, `profile` (`clean` \| `user`), `shell` (`{kind: "executable", path, clean_start?}` with `tty=true`), `tty` (interactive PTY), `yield_time_ms` (default `30,000`, max `300,000`), `timeout_ms`, `reload`, and optional `runner` (`local` \| `remote`).
  - `action: "interact"`: `session_id`, `chars` (stdin input for PTY), `yield_time_ms` (default `5,000`).
  - `action: "stop"`: `session_id`, `force`.
  - In browser/WASM workspaces (`src/builtins/browser_workspace_tools.zig`), `shell` projects to a completion-only `action: "run"` accepting commands up to 64 KB.
- **`monitor`** (shares `shell` approval/sandbox; disabled on WASM):
  - `action: "start" | "list" | "stop"`.
  - Streams command output or runs commands/prompts on a schedule (`every`: `30s` to `30d`, e.g. `5m`, `1d`), with optional `until` (case-sensitive line regex stop trigger), `label` (max 48 bytes), and `prompt` (up to 4096 bytes). Watches new commands for `2000ms` synchronously so immediate failures return inline; wakes the agent only when output or exit status changes (max 100 events per monitor).

#### 3. Web Tools (`src/tools/web/`)

- **`web_fetch`** (read-only): Fetches public `http(s)` URLs with URL/DNS policy checks, converts HTML to Markdown, caches results in session state, stores binary payloads as artifacts, and tags output as untrusted.
- **`web_search`** (read-only, provider-executed): Accepts `query` (min 2 chars), `allowed_domains`, and `blocked_domains`; enforces a `100,000`-character output cap and attaches citation/untrusted-content reminders.

#### 4. Agents, User Questions, Vision, Skills & Compaction Retrieval

- **`subagent`** (`src/tools/agent/subagent.zig`): Actions `message`, `wait`, `status`, `stop`, `close`, `approve`, `deny`. Spawns persistent named child agents in separate conversations with custom `instructions`, `model`, `effort`, `profile`, and `report` (`final` \| `every_turn` \| `never`). Queues up to 64 messages per child.
- **`ask_user_question`** (`src/tools/agent/ask_user_question.zig`): Accepts 1 to 20 structured questions, each with 2 to 6 `{label, description?}` options. Automatically appends a freeform `"Other"` input slot with full cursor editing and paste support. Inside subagents, routes questions to `"parent"` instead of interrupting the user.
- **`vision`** (`src/tools/agent/vision.zig`, `ask_only` approval): Inspects either `image_ids` (user-attached) or `paths` (workspace/home image paths) with a required `focus` prompt.
- **`toolbox`** (`src/tools/capabilities/toolbox.zig`): Keeps advertised tool schemas cache-stable while unlocking skills and MCP tools on demand via `open` (skill/MCP server/tool + `resource`/`offset`), `search` (`query`, `server`, `limit`, `cursor`), and `run` (exact MCP tool name + `arguments`, routed through normal permission checks).
- **`install_skill`** (`src/tools/skills/install_skill.zig`, approval required): Transactional staged installation with advisory locks and rollback into `~/.vouy/skills` from GitHub repos, local paths, `skills.vo.uy` URLs, `owner/repo@skill`, or `npx`/`bunx skills add` syntax. Also auto-discovers skills in `.vouy/skills`, `skills/`, and compatibility roots (`.claude`, `.codex`, `.opencode`, `.agents`, `.claw`).
- **`read_tool_result`** (`src/tools/session/read_tool_result.zig`): Reads truncated tool output handles (`handle`, `query`, `start_byte`, `byte_count`) or searches compacted history records (`search`: 1 to 3 phrases across `M<n>`/`T<n>`/`L<n>` records).

#### 5. Zig Engine MCP Host & Lifecycle Hooks

- **MCP Host (`src/builtins/mcp.zig`):** Merges `~/.vouy/mcp.json`, enabled mod servers, and project `.mcp.json` (with per-project trust), expands `${VAR}`, supports hot reload, and shares running MCP servers across sessions.
- **Lifecycle Hooks (`src/builtins/hooks.zig`, `app/src/hooks.rs`):** Includes built-in **Herdr** pane state reporting (`idle`/`working`/`blocked`) and completion sound hooks, plus user/project shell hooks (`~/.vouy/hooks.json`, `.vouy/hooks.json`, gated behind `experimental.hooks` and managed with trust verification).

---

### Part B: Rust Desktop App Host Tools

#### 1. `todo` & `bg_task`

- **`todo`:** Updates the live session checklist (`items: [{content, status: "pending" | "in_progress" | "completed"}]`), rendered inline in chat and in the Right Sidepanel **Tasks** tab.
- **`bg_task`** (`app/src/bg_task.rs`): Actions `start`, `status`, `wait`, `stop`, `list` with `command`, `cwd`, `task_id`, `timeout_secs` (1 to 600, default 120). Spawns `sh -c` on Unix or silent `cmd /C` (`CREATE_NO_WINDOW`) on Windows with async stdout/stderr reader threads (24 KB rolling ring buffer trimmed to 16 KB; returns 4 KB tail on `status` and 6 KB tail on `wait`).

#### 2. `computer_use` (Full Cross-Platform Desktop Control)

Gated by the `computer_use` preference (enabled by default; implemented in `app/src/computer.rs` and platform daemons). Exposes **31 actions**:

- **Inspection & Windows:** `inspect_state` (low-token active window + open windows + focused UI tree), `list_windows`, `list_apps`, `focus_window`, `window_action` (`focus` \| `activate` \| `maximize` \| `minimize` \| `close` \| `move_resize` + `bounds`), `read_ui`, `read_screen`, `click_text`, `screenshot` (default `max_width: 1280` JPEG).
- **Pointer, Keyboard & Clipboard:** `click`, `double_click`, `right_click`, `middle_click`, `move`, `drag` (`to_x`, `to_y`), `type` (`text`), `key` (`combo`), `scroll` (`dy`, `dx`), `clipboard_get`, `clipboard_set` (`x`/`y`/`w`/`h` accept normalized `0..1` coordinates or raw screen pixels).
- **Apps, Browsers & Batching:** `open_app`, `open_url`, `browser` (targets `firefox`, `chrome`, `chromium`, `brave`, `edge`, `safari` with actions `open_url`, `new_tab`, `close_tab`, `next_tab`, `prev_tab`, `address_bar`, `navigate`, `back`, `forward`, `refresh`/`reload`, `find`, `scroll_down`, `scroll_up`, `zoom_in`, `zoom_out`, `devtools`, `list_tabs`), `batch` (up to 32 sub-actions in one round trip with optional `continue_on_error`), `wait` (`10` to `10000` ms), `applescript` (macOS only).
- **Visual Guidance Overlays:** `pill` (`text`, `ttl`), `callout` / `highlight` / `point` (`x`, `y`, `w`, `h`, `text`, `ttl`), `hide_overlay`.

**Platform Backends:**
- **Linux (`cu_linux_daemon.py` + `cu_overlay.py`):**
  - *Input:* Native Wayland `org.freedesktop.portal.RemoteDesktop` + `ScreenCast` D-Bus session. Persists `restore_token` in `~/.vouy/cu_portal_token` (`0600`) so portal permission is granted once. Uses `NotifyPointerMotionAbsolute`, `NotifyPointerButton`, `NotifyPointerAxisDiscrete`, `NotifyKeyboardKeysym`, and `wl-copy` + `Ctrl+V` for multiline/Unicode text. Falls back to `ydotool`, `wtype`, and `xdotool`.
  - *Windows & UI Tree:* KDE Plasma 6 KWin dynamic D-Bus scripting (`qdbus-qt6`/`qdbus`), Hyprland (`hyprctl`), and X11 (`wmctrl`). Walks the accessibility tree via AT-SPI2 (`pyatspi`) for `read_ui` and `click_text`. Lists Chromium tabs via CDP (`127.0.0.1:9222/json/list`) with AT-SPI2 fallback. Screenshots via `spectacle`/`grim`/`gnome-screenshot`/`scrot`/`import`.
  - *Visual Overlay (`cu_overlay.py`):* PySide6 Qt6 click-through frameless fullscreen overlay rendering a 60fps bright-blue and sky-blue (`#2f6ef5` to `#bae6fd`) breathing screen-edge aura with orbiting perimeter light waves, a chunky rounded bright-blue cursor with spring physics, motion trail, click ripples, micro status pill, drag boxes, callout highlights, and a frosted-white top-center Sky-style pill. Auto-fades when idle or when the turn ends.
- **Windows (`cu_windows_daemon.ps1`):**
  - *Input & Windows:* Persistent silent PowerShell worker (`CREATE_NO_WINDOW`, `-WindowStyle Hidden`) using Win32 P/Invoke (`EnumWindows`, `SetForegroundWindow`, `ShowWindow`, `MoveWindow`, `WM_CLOSE`, cubic-eased `SetCursorPos`, `mouse_event`, `keybd_event`) plus `SendKeys`/Clipboard paste.
  - *UI Tree & Screenshots:* .NET `UIAutomationClient` (`AutomationElement.FromHandle` + `TreeScope.Descendants`) and GDI `Graphics.CopyFromScreen` with `HighQualityBicubic` JPEG downscaling.
  - *Visual Overlay:* Background STA WinForms layered click-through window (`WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`) drawing a bright-blue border frame, rounded blue cursor, status badge, callout boxes, and top-center Sky pill.
- **macOS (`app/apple/glide_hud.swift` + `computer.rs`):**
  - *Input & UI:* `CGEvent` posted to `.cghidEventTap` (pointer move, clicks, interpolated drag, pixel scroll, Unicode UTF-16 typing, modifier key combos), `AXUIElement` Accessibility tree inspection, AppleScript `System Events`, `screencapture` + `sips`, and `pbpaste`/`pbcopy`.
  - *Overlay & HUD:* Floating glassmorphic `GlideHUDPanel` (`NSGlassEffectView` on macOS 26+ / `NSVisualEffectView` fallback) plus borderless screen-saver-level `GlideAnnotationOverlay` for blue circles/boxes and label pills.

#### 3. `browser_inspect` & `browser_screenshot` (`app/src/preview.rs`)

- **`browser_inspect`:** Optional `url` (normalizes `:3000`, `localhost`, paths, bare domains). Loads the URL in Vouy's embedded browser and returns JSON containing `url`, `loading`, `errorCount`, JS `console` logs, and `dom` summary (`title`, `headings` H1-H3, visible text summary, link count).
- **`browser_screenshot`:** Captures a PNG snapshot of the embedded browser into `~/.vouy/cache/preview/shot-<ts>.png` and returns the path, current `url`, and `errorCount`.
- **Backends:**
  - **Linux (`app/src/linux_browser.py`):** Offscreen Chromium `PySide6.QtWebEngineWidgets.QWebEngineView` controlled over JSON-lines (full JS, WebGL, LocalStorage). Streams live JPEG frames directly into GPUI (avoiding Wayland subsurface clipping), forwards real Qt mouse/scroll/keyboard events, intercepts JS console/errors, supports hover/click CSS-selector element inspection, and saves PNG snapshots.
  - **macOS (`app/apple/preview.swift`):** Native `WKWebView` attached to the GPUI `NSView` with `developerExtrasEnabled`, injected JS console/error interceptor via `WKScriptMessageHandler`, hover/click element inspector, DOM evaluation, and `takeSnapshot`.
  - **Windows:** External browser launch fallback (`preview::supported()` is currently `false`).

#### 4. `folio` (`app/src/folios.rs`)

Actions: `create`, `update`, `list`, `delete` with `id`, `title`, `kind`, `content`. Stored per session in `~/.vouy/folios/<scope>/<slug>.json` with auto-incrementing `version`. Creating or updating a Folio automatically opens the Right Sidepanel **Folios** tab.

**All 13 Supported Folio Kinds:**

| Kind | Badge | Extension | Native Renderer / Behavior |
| --- | --- | --- | --- |
| `markdown` | Doc | `.md` | Rich Markdown renderer |
| `mdx` | MDX | `.mdx` | Rich Markdown/MDX renderer |
| `code` | Code | `.txt` | Syntax-highlighted code block |
| `html` | HTML | `.html` | Sandboxed preview in Browser with strict CSP (`connect-src 'none'`) |
| `chart` | Chart | `.json` | Native horizontal bar chart (parses JSON `[{label,value}]` or CSV `label,value`) |
| `table` | Table | `.csv` | Native table view (JSON array-of-objects or CSV/TSV, up to 120 rows) |
| `spreadsheet` | Sheet | `.csv` | Tabular spreadsheet view |
| `presentation` | Slides | `.html` | Slide deck split on `\n---` with Previous/Next navigation + slide counter |
| `diagram` | Diagram | `.mmd` | Sandboxed Mermaid/HTML diagram preview |
| `diff` | Diff | `.diff` | Syntax-tinted unified diff viewer |
| `3d` | 3D | `.obj` | Sandboxed 3D preview |
| `media` | Media | *(image)* | Inline image viewer |
| `terminal` | Terminal | `.log` | Monospace terminal log view |

Folios can also be edited inline, toggled to raw source, copied, or safely exported to `<cwd>/.vouy-folios/<id>.<ext>`.

#### 5. `crew_delegate` (`app/src/crew.rs`)

Actions: `list`, `delegate` (`agent` single or `agents` array for parallel runs, `task`).
- Ships with 5 starter mates: `project-mate` (Project Coordinator), `design-mate` (Product Designer), `writing-mate` (Technical Writer), `research-mate` (Technical Researcher), and `qa-mate` (Quality Engineer).
- Automatically picks the best mate by keyword/role/tag if `agent` is omitted (`select_best_agent`).
- Runs multiple mates concurrently up to `max_concurrent_agents` (default `4`, clamped `1..12`), deduplicates in-flight `(agent, task)` requests, forwards `@mentions` to teammates in parallel, streams `[[status: ...]]` progress tags, and saves interrupted-run checkpoints in `~/.vouy/crew/checkpoints/`.

#### 6. `team_ask` (Currents, `app/src/team.rs`)

Params: `prompt` (required), `models` (optional list). Gated by the `agent_team` preference. Queries up to 4 configured providers in parallel (`curl --max-time 35`, `max_tokens: 700`), automatically adapting to `OpenAiChat`, `AnthropicMessages`, and `Gemini` protocols, and returns `{consulted, responses}` for synthesis.

#### 7. `memory_manage` (`app/src/memory.rs`)

Actions: `list`, `search`, `add`, `update`, `toggle`, `delete` with `scope` (`global` \| `project` \| `all`), `category`, `content`, `tags`, `query`, `id`, `enabled`, `limit` (`1..25`).
- Backed by SQLite `memories` table in `~/.vouy/vouy.db` (one-time migration from legacy `~/.vouy/memory.md`).
- **Secret & PII Guard (`contains_secret`):** Automatically rejects PEM private keys, OpenAI/Anthropic/OpenRouter/GitHub/Google/xAI/Slack/AWS keys (`sk-ant-`, `sk-proj-`, `sk-live-`, `sk-or-v1-`, `ghp_`, `github_pat_`, `aiza`, `xai-`, `xoxb-`, `akia`), JWTs (`eyJ...`), and inline `api_key=`/`password=` assignments.
- **Scored Top-K Injection:** Ranks memories by project scope (`+4`), profile/preference category (`+2`), and query token overlap (`+3` per token), injecting up to 8 memories (max 1600 bytes) into session instructions.

#### 8. `media_generate` & `document_create` (`app/src/multimodal.rs`)

- **`media_generate`:** `modality` (`image` \| `audio` \| `video`), `prompt`, optional `model`, `size` (`1024x1024`), `voice` (`alloy`).
  - *Image:* Routes via `image_model` (default `openai/gpt-image-1`) to OpenAI (`/v1/images/generations`), xAI (`/v1/images/generations`), or OpenRouter (`/v1/chat/completions` with `modalities: ["image","text"]`), saving PNGs into `<cwd>/.vouy-media/` (or `~/.vouy/media/`).
  - *Audio:* Supports OpenAI TTS (`/v1/audio/speech` -> MP3), macOS `say -o` (AIFF), and Linux local Kokoro neural TTS or `espeak-ng` (WAV).
  - *Video:* Honestly reports when async video job polling is not enabled and recommends an MCP video connector rather than fabricating output.
- **`document_create`:** `format` (`markdown` \| `html` \| `presentation` \| `spreadsheet` \| `csv` \| `chart` \| `svg` \| `3d` \| `obj` \| `json`), `title`, `content`, `output_path`, `slides`, `data`. Writes real files to disk, including keyboard-navigable HTML slide decks (`Left`/`Right`/`Space`), SVG bar charts from `data`, and Wavefront `.obj` 3D meshes.

#### 9. `ios_simulator` (macOS Only, `app/src/ios_sim.rs`)

Registered automatically on macOS when Xcode simulators are detected.
- Actions: `list`, `boot`, `shutdown`, `screenshot`, `open_url`, `install`, `launch` (`udid`, `device` name substring, `url`, `app_path`, `bundle_id`).
- Wraps `xcrun simctl`, renders live JPEG frames scaled via `sips -Z 760` inside an iPhone 17 bezel in the Right Sidepanel, and sends touch taps via Facebook `idb ui tap` (mapped to `393x852` logical points).

#### 10. macOS Communication, Voice & Apple Foundation Models Bridges

- **`imessage_send` (macOS only, `app/src/imessage_bridge.rs`):** Sends messages and optional image attachments through Apple `Messages` via AppleScript. Paired with a 24/7 incoming bridge that polls `~/Library/Messages/chat.db` (read-only SQLite, requires Full Disk Access), wakes the Mac via `caffeinate -u`/`-i` if enabled, and handles incoming commands:
  - `projects` / `list`: lists known projects
  - `in <project>: <task>`: runs a task in a specific project
  - `dynamic: <task>` / `anywhere: <task>`: runs in `$HOME`
  - `remind <when>: <message>`: creates a Tide reminder
- **`email_send` (macOS only, `app/src/config.rs`):** Sends background updates via Apple `Mail` AppleScript (`subject`, `message`) to configured `email_to` recipients using optional `email_from`.
- **`voice_call` (macOS only, `app/src/imessage_bridge.rs`):** Actions `call` (opens `facetime-audio://<target>`), `speak` (prefers local MLX `Kokoro-82M` with `afplay`, falls back to `say`), and `status` (reports installed local voice tools, Wake Mac, and Full Disk Access state).
- **Glide Live Voice:**
  - *macOS (`app/apple/preview.swift`):* `AVAudioEngine` mic tap with RMS VAD + Apple `SFSpeechRecognizer` live partial transcription; TTS via `~/.vouy/voice-venv/bin/edge-tts` (`en-US-AvaMultilingualNeural`) + `afplay` with `AVSpeechSynthesizer` fallback.
  - *Linux (`app/src/linux_voice.rs`):* One-click local neural voice environment (`~/.vouy/voice-env`) running **Kokoro-82M ONNX** (`af_heart`, played via `pw-play`/`paplay`/`aplay`) and **faster-whisper** (`tiny.en`, int8 CPU, fed by 16 kHz PCM from `parecord`/`arecord` with 560ms silence VAD).
- **Apple Foundation Models (`app/src/apple_fm.rs`, `app/apple/fm.swift`):** On macOS 26+, exposes on-device `SystemLanguageModel.default` as a local OpenAI-compatible HTTP server (`http://127.0.0.1:11436/v1`, model `apple-on-device`, auto-registered as provider `apple`), using Swift `DynamicGenerationSchema` guided generation for structured two-phase tool calling.

---

## 4. Desktop Workspace Walkthrough (0 to End)

### 1. First Launch & Onboarding (`view_onboarding.rs`)

Vouy requires **zero forced login**. Onboarding has 7 lightweight screens (steps 0 through 6), and every step can be skipped immediately with **"Set up later"** or **"Skip"**:

0. **Welcome:** Brand wordmark, capability pills, **"Get started"**, and **"Set up later"**.
1. **Theme:** Visual preview cards for **Dark**, **Light**, and **System**.
2. **Language:** 3-column grid of all **20 built-in locales** (`en`, `zh`, `zh-TW`, `ja`, `ko`, `ar`, `fr`, `es`, `de`, `pt-BR`, `ru`, `it`, `tr`, `hi`, `fa`, `nl`, `pl`, `uk`, `id`, `vi`).
3. **Providers:** Quick-connect cards for featured providers (`codex`, `anthropic`, `gemini`, `openrouter`, `grok`, `deepseek`, `copilot`, `kimi-code`, `ollama-local`, `apple`). Selecting API-key, local, or custom endpoints jumps straight to **Settings -> Providers**, where any `http://` or `https://` endpoint can be added.
4. **Role:** Local-only personalization (*Software developer*, *Product designer*, *Founder or indie maker*, *Student or researcher*), saved into `profile_role` and SQLite memory.
5. **Notifications:** Opt into or skip background completion alerts.
6. **Done:** **"Start building"** drops straight into the workspace.

### 2. Connecting Providers & Custom Endpoints (`view_settings.rs`, `view_provider.rs`, `oauth.rs`, `config.rs`)

Open **Settings -> Providers** (`Cmd/Ctrl + ,` or `/providers`) to connect any combination of cloud, account-based, or local models:

- **2 Built-in Account Logins:** **Grok** (`grok-auth.json`) and **ChatGPT / Codex** (`chatgpt-auth.json`).
- **5 OAuth / Browser / Device Sign-In Flows:**
  - **OpenRouter:** RFC 7636 PKCE OAuth (`https://openrouter.ai/auth`).
  - **GitHub Copilot:** GitHub OAuth Device Flow (`copilot-token.json`).
  - **Kimi Code:** Kimi Device Flow (`kimi-oauth.json`).
  - **Xiaomi MiMo:** X25519 + AES-256-GCM encrypted browser callback.
  - **Ollama Cloud:** Runs `ollama signin` and fetches `-cloud` models from `https://ollama.com/api/tags`.
- **Apple Intelligence (`apple`):** Auto-detected on-device macOS 26+ Foundation Models (`127.0.0.1:11436/v1`).
- **61 Built-in Provider Presets:** `copilot`, `openrouter`, `meta-muse`, `anthropic`, `deepseek`, `xai`, `gemini`, `mistral`, `groq`, `cerebras`, `together`, `fireworks`, `deepinfra`, `huggingface`, `nebius`, `sambanova`, `cohere`, `perplexity`, `requesty`, `moonshot`, `kimi-code`, `zai`, `zai-coding`, `qwen`, `minimax`, `mimo`, `opencode-zen`, `inception`, `venice`, `novita`, `chutes`, `baseten`, `siliconflow`, `vercel-ai-gateway`, `nvidia`, `hyperbolic`, `kilo`, `poe`, `nano-gpt`, `wandb`, `digitalocean`, `scaleway`, `ovhcloud`, `friendli`, `featherless`, `parasail`, `upstage`, `arcee`, `stepfun`, `byteplus`, `volcengine`, `zhipu`, `moonshot-cn`, `minimax-cn`, `siliconflow-cn`, `lmstudio`, `ollama-local`, `ollama-cloud`, `llama-cpp`, `vllm`, `jan`. The local ones need no key: `lmstudio` (`:1234`), `ollama-local` (`:11434`), `llama-cpp` (`:9931`), `vllm` (`:8000`), and `jan` (`:1337`).
- **Custom HTTP & HTTPS Endpoints:** Add any self-hosted or compatible server (`vLLM`, `llama.cpp`, LiteLLM, corporate gateways) using either `http://` or `https://` URLs, choosing from 3 wire protocols (`openai-chat-completions`, `anthropic-messages`, `openai-responses`) and toggling **"Needs an API key"** on or off. One provider holds up to 256 models: **Find models** lists what the server offers, or type the IDs yourself. **Test** checks the connection before you save, and **Edit** changes the provider later. All keys stay locally in `~/.vouy/keys.json` (`0600`).

### 3. Left Sidebar & Topbar (`view_sidebar.rs`)

- **Sidebar (`260px`):**
  - Top actions: **New task**, **Search** (instant title filter + async full-transcript content search once query >= 3 chars), **Tides**, **Crew**, and **Extensions**.
  - **Projects & Threads:** Add folders (`Open folder` / `New project`), customize each project with 12 icons and 7 colors, pin/unpin, rename, or remove. Each project lists 5 recent threads with **"Show more"**, hover **Fork**, **Archive/Unarchive**, two-click **Delete?**, running spinners, unseen dots, and an **Archived** toggle.
  - Footer: Update banner (when available), **Settings**, and **Glide** launch button.
- **Topbar:** Breadcrumb (`Project / Thread`), **Fork** button, and contextual right-side chips: **Browser** (appears automatically when a localhost dev server URL is detected in tool output), **Changes** (file count + `+adds -dels`), and **Side panel** toggle.

### 4. Chat Transcript, Model Picker, Effort Slider & Context Meter (`view_chat.rs`)

- **Transcript Craft:**
  - Displays the latest 12 turns with **"Show N earlier messages"** pagination.
  - **Thinking blocks:** Collapsed by default to `"Thought for Ns"` with a live shimmer and 6 trailing preview lines while streaming; click to expand.
  - **Smart Tool Grouping:** Consecutive read/search calls collapse into **Explore** groups (`"Explored X files and Y searches"`); consecutive shell runs without diffs group into **Runs** (`"Ran N commands"`). Earlier steps fold cleanly during long runs so the active work stays readable.
  - **Inline Controls:** Hover **Edit/Copy** on user messages, **Copy/Retry** on assistant messages, clickable follow-up chips (`[[followups: ...]]`), inline permission approval cards, and numbered clickable options plus freeform text box for `ask_user_question`.
- **Composer Controls:**
  - **Left side:** `+` file attachment picker (also supports clipboard image paste `Cmd/Ctrl + V` and `@` file drops, displaying up to 4 thumbnail/pill chips + `+N`), and **Mode** selector (`auto`, `ask`, `full-access`).
  - **Model Picker Dropdown (`292px` wide):** Live search box merging ACP models and dynamically fetched `/models` + Ollama `/api/tags` catalogs, **"Connect more providers..."**, and an embedded **6-Level Effort Slider** (`Low`, `Medium`, `High`, `Extra`, `Max`, `Ultracode`) separated by a hairline divider whenever the active model supports effort. Selecting **Ultracode** highlights the badge in violet (`#6219f3` light / `#8654fb` dark) with a pixel-dot lattice animation (respecting `reduced_motion`).
  - **Context Window Meter:** Live circular ring + monospace `used / window` readout (e.g., `42.5k / 200k`) with hover percentage tooltip, shifting to warning tones above 60% and danger tones above 85%.
  - **Empty-Thread Sub-bar:** Quick pickers to switch **Project** (`Dynamic (anywhere)` or any workspace) and **Instance** (`Local` or any saved remote Vouy server).

### 5. Composer `/` Slash Commands & `@` Mentions

**Slash Commands (`/`, typed at the start of the composer):**
- **App Commands:** `/new`, `/settings`, `/skills`, `/providers`, `/shortcuts`.
- **Engine ACP Commands:** `/compact`, `/rename <title>`, `/help`, `/status`, `/usage`, `/cost`, `/credits`, `/doctor`, `/version`, `/model`, `/effort`, `/fast`, `/ultrafast`, `/provider`, `/permissions`, `/mcp`, `/hook`, `/mods` (when enabled), `/workspace`, `/sessions`, `/models`.

**`@` Mentions (typed at start or after a space):**
- Displays up to 4 configured MCP servers (inserts `@server_name `) and up to 10 ranked workspace files/directories (selecting a file attaches it directly to the composer).

### 6. Right Sidepanel (`view_right.rs`)

Default width is `440px` with a `5px` left-edge drag handle supporting **wide resizing from `300px` up to `1600px`** (`(window_width - 260).clamp(760, 1600)`). Open or close any combination of its 6 tabs:

1. **Review:** Live session edits merged with `git diff HEAD` / `--cached` / untracked files, total `+adds -dels`, one-click **Undo** (`git checkout -- .`), expandable syntax-highlighted unified diffs (up to 400 lines per file), and **Open** jump-to-file.
2. **Files:** Project tree (depth 12, ignoring `node_modules`, `target`, `.git`, `dist`, `build`, `.zig-cache`) with live filename search and a virtualized syntax-highlighted code viewer (`512 KB` / `2000 lines` cap + **Open externally**).
3. **Browser:** Embedded live browser (Chromium WebEngine on Linux, `WKWebView` on macOS) with URL bar, **Back/Forward**, **Inspect element** (clicking a DOM element captures a screenshot, attaches it, and inserts `Inspecting \`selector\` ("text") on <url>: ` into the composer), **Screenshot**, and a `160px` **Console** drawer with error counter badge and one-click **"Fix errors"** prompt insertion.
4. **Folios:** Tabbed workspace for all 13 Folio kinds with **New (`+`)**, **Source** toggle, inline edit & versioned save, sandboxed **Open Preview**, **Copy**, **Export** (to `.vouy-folios/`), and **Delete**.
5. **Tasks:** Live session **To-dos** checklist and active/completed **Subagents** status tracker.
6. **iOS Simulator (macOS):** Simulator device selector, **Start/Stop**, **Open Simulator.app**, live iPhone 17 bezel screen with click-to-tap (`idb`), and **Screenshot** strip attached to the composer.

### 7. Crew AI (`view_crew.rs`, `crew.rs`)

Dedicated multi-agent teammate view accessible from the left sidebar:
- Start from scratch or click **"Load starter crew"** to create the 5 default mates (*Project*, *Design*, *Writing*, *Research*, *QA*).
- Customize each mate in the `302px` inspector: 8 avatars, 8 accent colors, name, role, personality/instructions, specialty tags, pin status (up to 4 pinned avatars in the sidebar strip), and host instance (`Local` or remote server).
- Live streaming responses display thoughts, tool summaries, and `[[status: ...]]` updates. Mentioning `@teammate` in a user message or bot reply triggers parallel handoffs (up to `max_concurrent_agents`) logged cleanly into both threads.

### 8. Glide Mode (`view_glide.rs`, `apple/glide_hud.swift`)

Real-time voice, live screen watching, and desktop control:
- **macOS Floating HUD:** Borderless `510x46px` Liquid Glass pill (`NSGlassEffectView` on macOS 26+ / `NSVisualEffectView` fallback) floating across all Spaces and fullscreen apps, with a 7-bar audio waveform toggle, live transcript/text box, `<Model> · Instant / Thinking` selector, **Watch Screen** toggle, and a global **`Esc` x 2** (within `0.48s`) emergency stop shortcut.
- **In-App Glide View (Linux & fallback):** Live voice toggle, 1.8s screen-watch capture, one-click installer for local **Kokoro TTS + faster-whisper STT** (~340 MB), live audio meter, and **Instant / Thinking** toggle. Local Ollama models fast-path directly to `http://127.0.0.1:11434/api/chat`; other models run through `vouy ask --no-save`.

### 9. Tides Background Automations (`view_tides.rs`, `tides.rs`)

Scheduled autonomous tasks with 3 tabs (**Tides**, **Templates**, **Run history**):
- **5 Starter Templates:** *Morning email brief* (daily `08:00`), *Daily repo changelog* (daily `09:00`), *Hourly bug scan* (every `1h`), *PR & issue triage* (daily `10:00`), and *Dependency audit* (daily `18:00`).
- **Schedules:** Daily at `HH:MM` or repeating intervals (`minutes`, `hours`, `days`).
- **Per-Tide Access Levels:** Click to cycle `read` (read/search/fetch only) -> `edit` (adds file edits/moves/deletes) -> `full` (adds shell execution without prompting).
- **Always-On Background Daemon ("Run Tides when Vouy is closed"):** Installs a native user service on macOS (`~/Library/LaunchAgents/uy.vo.vouy.tides.plist`), Linux (`~/.config/systemd/user/uy.vo.vouy.tides.service`), or Windows (Task Scheduler `"Vouy Tides"` on logon), coordinated by `~/.vouy/tides.lock`. Also toggles **Keep awake** (`caffeinate -i` / `systemd-inhibit`).

### 10. Settings & Extensions Walkthrough (`view_settings.rs`, `view_extensions.rs`)

Every Settings section is searchable via the top sidebar filter:

| Section | What You Configure |
| --- | --- |
| **General** | Reply font (`Geist`/`System`/`Mono`), Language (20 locales), Beta toggles (`Crew`, `Glide`), **Route** automatic model failover chain (`route.rs`), Notifications & sound chimes, macOS Menu Bar icon, Keep awake, Reduced motion, Cache clear, macOS iMessage/Email/Voice bridges, **Personal Remote Server & Tunnels**, Remote instances, and HTTP/HTTPS/SOCKS5 Proxy (`desktop.json`). |
| **Appearance** | System/Light/Dark mode; **11 built-in presets** (6 Dark: *Graphite*, *Pitch*, *Midnight*, *Moss*, *Ember*, *Plum*; 5 Light: *Paper*, *Linen*, *Sky*, *Sage*, *Rose*); custom 96-swatch + hex pickers for Accent, Background, and Text; custom background image; Rounded canvas, Dithered backdrop, Backdrop wave shimmer, and See-through sidebar blur. |
| **Memory** | Master memory toggle, add Global or Project notes (secret/key filter enforced), per-memory enable/disable and delete. |
| **Import** | One-click **Multi-CLI Import** (`import.rs`) into CRC-32C-verified Vouy v2 sessions (deduplicated by SHA-256) from **8 tools**: **Claude Code**, **Codex CLI**, **OpenCode**, **Antigravity**, **Gemini CLI**, **Cursor** (projects), **Aider**, and **Continue**. |
| **Providers** | Connect account/OAuth/device providers, Apple Intelligence, 31 presets, or custom HTTP+HTTPS endpoints. |
| **Agent & Runtime** | Persistent mode, Auto-compaction threshold (`45%` / `65%` / `80%`), Effort Slider, Multimodal model defaults (Image, Audio, Video), Prompt caching, Keep Anthropic cache warm, Compact greeting context, Max parallel agents (`2`/`4`/`6`/`8`), Currents multi-model synthesis, and Computer use toggle. |
| **Extensions** | 5 tabs: **Connectors** (42 connectors across 8 categories, 17 one-click MCP installs: GitHub, Linear, Atlassian, Sentry, Vercel, Cloudflare, Figma, Canva, Webflow, Slack, Intercom, Stripe, HubSpot, Asana, Supabase, Datadog, Notion), **MCP servers** (HTTP/HTTPS & stdio), **Skills** (`~/.vouy/skills` + Git URL import), **Subagents & rules** (`~/.vouy/agents` + global/project `AGENTS.md`), and **Plugins / Hooks** (trust & toggle `hooks.json`). |
| **Shortcuts** | Complete reference of global keyboard shortcuts. |
| **Usage** | 7-day & all-time token/USD KPIs, GitHub-style daily activity heatmap, top-30 **By model** and top-20 **By task** breakdowns. |
| **About** | App version, Check for updates / auto-update toggle (`update.rs`, SHA-256 verified), embedded changelog, and local panic crash report viewer (`~/.vouy/crashes/`). |

### Global Keyboard Shortcuts

(`Cmd` on macOS, `Ctrl` on Linux/Windows)

| Shortcut | Action |
| --- | --- |
| `Cmd/Ctrl + N` | Start a new task |
| `Cmd/Ctrl + K` | Open sidebar and search threads |
| `Cmd/Ctrl + L` | Focus composer |
| `Cmd/Ctrl + .` | Stop running task |
| `Cmd/Ctrl + B` | Toggle left sidebar |
| `Cmd/Ctrl + J` | Toggle right sidepanel |
| `Cmd/Ctrl + O` | Open project folder |
| `Cmd/Ctrl + ,` | Open Settings |
| `Cmd/Ctrl + /` | Show keyboard shortcuts modal |
| `Cmd/Ctrl + [` / `]` | Navigate back / forward |
| `Cmd/Ctrl + Q` | Quit Vouy |
| `1`..`6` / Arrows / `Home` / `End` | Adjust focused Effort Slider (`Low` through `Ultracode`) |
| `Esc` x 2 *(macOS Glide HUD)* | Global emergency stop for voice, inference, and annotations |

---

## 5. CLI Reference, Environment Variables & Remote Server

### Installing Vouy

**macOS & Linux (`site/install`):**
```bash
# Install CLI + desktop app automatically (when on macOS or Linux desktop)
curl -fsSL https://agents.vo.uy/install | sh

# CLI only (installs `vouy` to ~/.local/bin)
curl -fsSL https://agents.vo.uy/install | sh -s -- --cli

# Force desktop AppImage installation on Linux
curl -fsSL https://agents.vo.uy/install | sh -s -- --app
```
Downloads SHA-256-verified archives from `https://agents.vo.uy` (overridable via `VOUY_SITE`). Installs the CLI to `$VOUY_BIN` (default `~/.local/bin/vouy`), macOS app to `/Applications/Vouy.app` (or `~/Applications`), and Linux AppImage to `~/Applications/Vouy.AppImage` with desktop entry `~/.local/share/applications/uy.vo.app.desktop` (requires FUSE 2 on Linux).

**Windows PowerShell (`site/install.ps1`):**
```powershell
# Install CLI + desktop app (prefers portable ZIP to %LOCALAPPDATA%\Programs\Vouy, falls back to VouySetup.exe)
irm https://agents.vo.uy/install.ps1 | iex
```
Installs `vouy.exe` to `%LOCALAPPDATA%\Programs\vouy\bin`, updates the User `Path`, verifies SHA-256 checksums, and creates Start Menu and Desktop shortcuts.

**Linux Remote Server (`site/install-server`):**
```bash
# Install Vouy Remote Server and enable systemd --user service on 0.0.0.0:7331
curl -fsSL https://agents.vo.uy/install-server | sh

# Custom host, port, and tunnel (cloudflared / tailscale / ngrok)
curl -fsSL https://agents.vo.uy/install-server | sh -s -- --host 0.0.0.0 --port 7331 --tunnel tailscale
```
Installs `~/.local/bin/vouy-server` (SHA-256 verified) and configures `~/.config/systemd/user/vouy-server.service` with `APPIMAGE_EXTRACT_AND_RUN=1` when `systemctl --user` is active.

### Interactive Session & Launch Flags

```bash
# Start interactive TUI session
vouy

# Start interactive session with an initial prompt
vouy "Refactor the auth middleware and run tests"

# Resume the last session in this workspace, or pick/target a session
vouy -c
vouy --resume
vouy -r <session-id|last|folder>
```

**Global & Launch Flags:**
- **Early flags:** `-c` / `--continue`, `-r` / `--resume [last|<id>|<folder>]`, `--lang <code>`, `-h` / `--help`, `-v` / `--version`.
- **Launch-wide flags (valid before subcommands):** `--context-limit <name=bytes|off>` (repeatable), `--add-dir <path>` (repeatable), `--no-additional-dirs`, `--tool-placement <tool=always|on_demand>` (repeatable).
- **Agent-run flags (15 total; `acp` accepts the first 12):**
  - Permissions: `--permission-mode <ask|auto|full-access>`, `--ask`, `--auto`, `--full-access`, `--yolo` (alias for `--full-access`).
  - Provider & model: `--provider <name>`, `--model <id>`, `--effort <low|medium|high|extra|max|ultracode>`, `--fast`, `--no-fast`, `--ultrafast`, `--no-ultrafast`.
  - Routing (`ask`, `pr`, `issue`, interactive): `--provider-order <a,b,...>`, `--provider-strict`, `--no-provider-strict`.
- **Interactive-only flags:** `--profile <name>`, `--instances <n>`, `--control-dir <path>`, `--control-key-fd <n>`.

### `vouy ask` (Headless Single-Shot Execution)

```bash
vouy ask [agent-run flags] \
  [--image PATH] \
  [--system TEXT] \
  [--json] \
  [--stream-events] \
  [--quiet] \
  [--prompt-permissions] \
  [--timeout <seconds>] \
  [--config <key=value>] \
  [--no-save] \
  [--no-color] \
  [--resume <last|<id>|<folder>>] \
  [--] "<prompt>"
```
Runs a task non-interactively with a 5-minute default retry budget for transient errors. Use `--stream-events` for newline-delimited streaming events (used by Crew AI and integrations) or `--json` for structured final output.

### `vouy acp` (ACP JSON-RPC 2.0 Server)

```bash
vouy acp [12 base agent-run flags] [--log-file <path>]
```
Starts the ACP JSON-RPC 2.0 protocol server over stdin/stdout. Used internally by the Vouy desktop app and available for external editor or host integrations.

### Complete CLI Subcommand Reference

#### Core Engine Subcommands (Zig)

| Subcommand | Usage & Key Options | Purpose |
| --- | --- | --- |
| `ask` | `vouy ask [flags] <prompt>` | Non-interactive task execution |
| `acp` | `vouy acp [flags] [--log-file <path>]` | Start ACP JSON-RPC stdio server |
| `pr` | `vouy pr [agent-run flags] [--create] [context]` | Draft or create a pull request |
| `issue` | `vouy issue [agent-run flags] [--create] [context]` | Draft or create an issue |
| `login` | `vouy login [woozlit\|google\|codex\|grok] [--api-key]` | Authenticate built-in providers (`openrouter` handled by desktop binary) |
| `logout` | `vouy logout [woozlit\|google\|codex\|grok] [--disconnect]` | Clear provider credentials |
| `status` | `vouy status [--json]` | Show active provider, model, auth, and workspace status |
| `permissions` | `vouy permissions [--json]` | Show current permission mode and policy |
| `models` | `vouy models [ls] [--json]` | List available models for the active provider |
| `provider` | `vouy provider <name>` | Switch the active provider |
| `mcp` | `vouy mcp <list\|show\|add\|remove\|login\|logout\|approve\|reject\|call>` | Manage global (`--global`) or project (`--project`) MCP servers and invoke tools (`mcp call list/search/help/TOOL`) |
| `hook` (`hooks`) | `vouy hook <list\|show\|trust\|untrust\|enable\|disable\|test\|log>` | Manage, trust, test, and inspect lifecycle hooks |
| `mod` (`mods`) | `vouy mod <list\|show\|add\|update\|enable\|disable\|remove>` | Manage experimental mods (`experimental.mods`) |
| `slack` | `vouy slack <install\|status\|refresh> [--json]` | Manage Slack integration (`~/.vouy/slack/installation.json`) |
| `doctor` | `vouy doctor [areas...\|--all] [--json] [--fix] [--deep]` | Diagnose & repair 8 areas: `install`, `config`, `auth`, `mcp`, `sessions`, `git`, `skills`, `themes` |
| `teams` | `vouy teams` | Inspect team/subagent setup |
| `session` | `vouy session <last\|current\|id\|id/agent> [--tail 1-1000] [--json]`; `session resume\|fork\|recover` | Inspect, resume, fork, or recover a session |
| `sessions` | `vouy sessions [ls] [--all] [--live] [--limit 1-100] [--cursor C] [--json]`; `sessions convert` | List, filter, or convert sessions |
| `credits` (`balance`) | `vouy credits [--json]` | Check gateway credit balance |
| `usage` | `vouy usage [--period today\|7d\|month] [--json]` | Show token and cost usage reports |
| `upgrade` (`update`) | `vouy upgrade [--channel stable\|dev] [--json]` | Self-upgrade the CLI |
| `workspace` | `vouy workspace [list\|add PATH\|remove PATH\|clear] [--json]` | Manage additional workspace directories |
| `config` | `vouy config [list\|get\|set\|unset\|schema] [--global\|--workspace] [--show-origin] [--json]` | Read, modify, or inspect configuration schema |
| `theme` | `vouy theme [list\|show\|check\|set\|schema] [--json]` | Manage CLI themes |
| `tides` | `vouy tides <list\|add\|rm\|pause\|resume\|access\|due\|start\|finish> [--json]` | Manage scheduled Tides (`serve` and `run` require the desktop binary) |
| `crew` | `vouy crew <list\|create\|rm\|pin\|history\|send> [--json]` | Manage and message Crew mates from the terminal |
| `completion` | `vouy completion <bash\|zsh\|fish>` | Output shell completion script |
| `help` | `vouy help` | Print CLI help |

#### Desktop Binary Subcommands (Rust `app/src/main.rs`)

| Subcommand | Usage | Purpose |
| --- | --- | --- |
| `--gui` | `vouy-app --gui` | Launch desktop window explicitly |
| `import` | `vouy-app import <scan\|list\|all\|claude\|codex\|opencode\|antigravity\|gemini\|cursor\|aider\|continue>` | Scan or import sessions and projects from 8 external AI CLIs |
| `memory` | `vouy-app memory <list\|ls [scope]\|search <query>\|add [--project\|--global] <note>\|rm <id>>` | Manage SQLite persistent memories |
| `remote-serve` | `vouy-app remote-serve [--host 127.0.0.1] [--port 7331] [--tunnel cloudflared\|tailscale\|ngrok]` | Run personal encrypted remote server |
| `tides serve` / `run` | `vouy-app tides serve [--with-app]` / `vouy-app tides run <id>` | Run the Tides background scheduler daemon (and macOS iMessage bridge) or execute one Tide immediately |
| `login openrouter` | `vouy-app login openrouter` | Run OpenRouter PKCE OAuth login |
| `copilot-token` / `kimi-token` / `provider-key` | `vouy-app provider-key <name>` | Print cached OAuth/API tokens for engine sharing |

### Key Environment Variables

- **Settings Overrides:** `VOUY_HOME`, `VOUY_LANG`, `VOUY_PROVIDER`, `VOUY_MODEL`, `VOUY_EFFORT`, `VOUY_FAST`, `VOUY_ULTRAFAST`, `VOUY_REVIEW_MODEL`, `VOUY_PROVIDER_ORDER`, `VOUY_PROVIDER_STRICT`, `VOUY_PERMISSION_MODE`, `VOUY_MAX_AGENT_STEPS`, `VOUY_AUTO_COMPACT_PERCENT`, `VOUY_THEME`, `VOUY_SOUND` (`off`/`on`/`max`), `VOUY_AUTO_UPGRADE`.
- **Performance & Routing:** `VOUY_TRIVIAL_FAST_PATH`, `VOUY_PROMPT_CACHING`, `VOUY_CACHE_WARMING` (all default `true`; disable with `0`/`false`/`off`/`no`).
- **Auth & Endpoints:** `VOUY_API_KEY`, `VOUY_AI_GATEWAY_API_KEY`, `VOUY_GEMINI_API_KEY`, `VOUY_GATEWAY_BASE_URL`, `VOUY_GATEWAY_CHAT_URL`, `VOUY_DISABLE_KEYCHAIN`, `VOUY_NO_OPEN_BROWSER`.
- **App & Build:** `VOUY_BIN`, `VOUY_SITE` (default `https://agents.vo.uy`), `VOUY_ZIG_TARGET`.
- **Diagnostics:** `VOUY_TRACE`, `VOUY_TRACE_LOG`, `VOUY_TRACE_SCOPES`, `VOUY_TRACE_STDERR`, `VOUY_HERDR`, `NO_COLOR`.
- **Injected into Agent Child Processes:** `AI_AGENT=vouy`, `VOUY_SESSION_ID`, `VOUY_AGENT`, `VOUY_PARENT_SESSION_ID`, `VOUY_BIN`, `COLORFGBG`.

### Remote Server (`vouy-app remote-serve`, `app/src/remote_server.rs`)

Self-host your own Vouy instance on a home server or VPS:

```bash
vouy-app remote-serve --host 0.0.0.0 --port 7331 --tunnel cloudflared
```

- **Authentication & Security:**
  - Passwords hashed with 100,000-round iterated salted SHA-256 (16-byte salt) and constant-time comparison; per-IP rate limiting returns `429` after 8 failures in 5 minutes.
  - 256-bit random URL-safe passkeys (stored hashed in `~/.vouy/remote.json`, `0600`) can authenticate directly via `Authorization: Bearer <token>` or exchange for 24-hour HMAC-SHA256 session tokens.
  - Implements X25519 + AES-256-GCM encryption helpers, strict security headers (`nosniff`, `no-store`, `X-Frame-Options: DENY`, `Referrer-Policy: no-referrer`), `16 KiB` header limit, and `1 MiB` body limit.
  - Built-in tunnel spawning for `cloudflared` (`*.trycloudflare.com`), `tailscale` (`funnel`, `*.ts.net`), and `ngrok` (`*.ngrok*`).
- **HTTP API Endpoints:**
  - `GET /health` *(unauthenticated)*: server version, `remote_control` flag, sandbox path.
  - `POST /auth/login` *(unauthenticated, rate-limited)*: `{ password }` or `{ passkey }` -> `{ token, expires_in: 86400 }`.
  - `GET /api/projects` *(auth)*: list registered projects.
  - `GET /api/status` *(auth)*: OS, arch, sandbox, `remote_control`, detected tunnel tools, active `tunnel_url`.
  - `POST /api/task` *(auth)*: `{ prompt, cwd? }` -> runs prompt in `cwd` (or `~/.vouy/sandbox`) and returns `{ ok, reply }`.
  - `POST /api/tides/trigger` *(auth)*: `{ name?, prompt? }` -> triggers a Tide from `~/.vouy/tides` and returns `{ ok, triggered, reply }`.
  - `POST /api/remote-control` *(auth + `remote_control` pref enabled)*: `{ action: "ping" | "list_projects" }`.

---

## 6. How to Build, Test, Install & Release (Bun-Only)

### Prerequisites

- **Zig `0.17.1`** (automatically downloaded by the build scripts if missing)
- **Stable Rust** (`rustc` and `cargo` via `rustup`, auto-installed if missing)
- **Bun** (required for all build, install, eval, and release scripts)
- **Platform native dependencies:**
  - *Linux:* `clang`, `cmake`, `pkg-config`, `libxkbcommon`, `libxkbcommon-x11`, Wayland, Vulkan, X11/XCB, `fontconfig`, `freetype`, OpenSSL, ALSA dev packages, plus FUSE 2 (`libfuse2t64` / `libfuse2` / `fuse-libs`) for AppImage packaging. The Linux build script detects `apt`, `dnf`, `pacman`, and `zypper` and installs missing packages automatically.
  - *macOS:* Xcode Command Line Tools (`swiftc` and macOS SDK for `preview.swift`, `glide_hud.swift`, and macOS 26+ `fm.swift`).
  - *Windows:* Visual Studio 2022 Build Tools (Desktop C++ workload + Windows 11 SDK with `fxc.exe` for GPUI D3D11 shaders) and NSIS (`makensis`) or Inno Setup 6 (`ISCC.exe`). `scripts/build-windows.ps1` auto-installs missing tools via `winget`.

### Building & Installing the Desktop App (From Repo Root)

Root `package.json` routes through `scripts/build.ts` to `scripts/build-app.sh` (Linux/macOS) or `scripts/build-windows.ps1` (Windows):

```bash
# Linux: builds Rust+Zig binary and packs app/dist/Vouy-<arch>.AppImage
bun run build:linux
# Build + install to ~/Applications/Vouy.AppImage + desktop entry
bun run install:linux

# macOS: builds app/dist/Vouy.app (bundle.sh) and app/dist/Vouy-<version>.dmg (make-dmg.sh)
bun run build:mac
# Build + install to /Applications/Vouy.app
bun run install:mac

# Windows (run on Windows): builds app/dist/Vouy.exe + NSIS app/dist/VouySetup.exe
bun run build:windows
# Build + launch VouySetup.exe (installs to %LOCALAPPDATA%\Programs\Vouy)
bun run install:windows
```

**Alternative `app/` Package Scripts (`cd app`):**
`app/package.json` (`app/scripts/build.ts`) separates build and install steps and supports triggering the manual GitHub Actions Windows runner from Linux/macOS (requires `gh auth login`):

```bash
cd app
bun run build:linux      # Builds app/dist/Vouy-x86_64.AppImage
bun run install:linux    # Installs previously built AppImage to ~/.local/bin/vouy.AppImage

bun run build:mac        # Runs app/bundle.sh -> app/dist/Vouy.app
bun run install:mac      # Copies app/dist/Vouy.app to /Applications/Vouy.app

bun run build:windows    # Dispatches .github/workflows/build.yml via `gh` and downloads artifacts to app/dist/windows/
bun run install:windows  # Runs app/dist/windows/VouySetup.exe on Windows
```

*(Windows cross-compilation from Linux via `scripts/build-app.sh windows` is only supported if precompiled D3D11 `.cso` shaders from a Windows build are supplied in `GPUI_SHADERS_DIR`.)*

### Direct Cargo & Zig Build Commands

```bash
# Build only the desktop binary (build.rs automatically runs `zig build app-lib`)
cd app && cargo build --release
# Optional Zig cross-target override: VOUY_ZIG_TARGET=x86_64-linux-gnu cargo build --release

# Build the standalone Zig CLI binary -> zig-out/bin/vouy
zig build -Doptimize=ReleaseSafe

# Build only the embedded static library -> zig-out/lib/libvouy_app.a
zig build app-lib -Doptimize=ReleaseFast

# Build and run the Zig CLI directly
zig build run -- --version
```

### Testing & Benchmarks

```bash
# Full Zig test suite (CLI unit tests, session manager + fault hooks, fuzz seeds, flight recorder)
zig build test

# Targeted Zig test suites & filters
zig build test-vouy -Dtest-filter=turn_router
zig build test-session-manager
zig build test-compile                    # Compile-check all tests without executing
zig build test -Dsanitize-thread=true     # ThreadSanitizer run
zig build fuzz                            # Replay saved fuzz corpora

# Rust desktop app tests
cd app && cargo test

# Bun evaluation suite (tests/evals/)
cd tests/evals && bun run eval
cd tests/evals && bun run eval:matrix

# Zig performance benchmarks
zig build run-bench-file-index
zig build run-bench-grep
zig build run-bench-ui-activity
zig build run-bench-approval-review
```

### Packaging & Publishing a Release (`scripts/release.ts`)

Use the Bun release script from the repository root to cross-compile all 5 CLI archives, gather desktop artifacts (AppImage, macOS `.app`/`.zip`/`.dmg`, Windows `VouySetup.exe` & portable `Vouy-windows-x86_64.zip`), generate `.sha256` sidecars, update `site/files/latest.txt`, `site/files/app-latest.txt`, and `site/latest.json`, and optionally rsync to the release host:

```bash
# Build all 5 CLI targets (macos-aarch64, macos-x86_64, linux-x86_64, linux-aarch64, windows-x86_64)
# and stage desktop artifacts from app/dist/ into site/
bun run release --cli --notes "Release summary shown in app update row"

# Include desktop builds produced on other machines
bun run release --cli \
  --add app/dist/Vouy-x86_64.AppImage \
  --add app/dist/Vouy-macos-arm64.dmg \
  --add app/dist/VouySetup.exe \
  --add app/dist/Vouy-windows-x86_64.zip \
  --notes "Atomic multi-edit edit_file, effort slider, and clean long-run UI"

# Upload staged site/ directory via rsync (or set VOUY_SITE_DEST)
bun run release --upload user@host:/var/www/agents.vo.uy
```

**Produced Release Artifacts (`site/files/`):**
- **CLI Archives (`<engineVersion>`):** `vouy-macos-aarch64.tar.gz`, `vouy-macos-x86_64.tar.gz`, `vouy-linux-x86_64.tar.gz`, `vouy-linux-aarch64.tar.gz`, `vouy-windows-x86_64.zip` (each built with `zig build -Dtarget=<triple> -Doptimize=ReleaseSafe` and paired with `.sha256`).
- **Desktop App (`<appVersion>`):** `Vouy-linux-x86_64.AppImage`, `Vouy-linux-aarch64.AppImage`, `Vouy-macos-aarch64.dmg` / `.zip`, `Vouy-macos-x86_64.dmg` / `.zip`, `VouySetup-windows-x86_64.exe`, and `Vouy-windows-x86_64.zip`.
- **GitHub Actions CI (`.github/workflows/build.yml`):** Manual `workflow_dispatch` workflow building **Linux** (`ubuntu-24.04` -> `Vouy-x86_64.AppImage`), **Windows** (`windows-latest` + Inno Setup 6 `app/installer/vouy.iss` -> `vouy-app.exe` + `VouySetup.exe`), and **macOS** (`macos-15` -> `Vouy-macos-arm64.dmg`) in parallel.
