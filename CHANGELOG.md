# Changelog

All notable changes to Vouy are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Added
- **Custom Provider Pop-up:** "Add a custom provider" in Settings > Providers now opens a pop-up. One provider can hold several models: find them on the server, search and pick them, or type their IDs. Test checks the connection before you save.
- **Edit Custom Providers:** Change the format, address, key or models of a provider you added, without removing it first.

### Changed
- **Model Menu:** A custom provider shows exactly the models you picked for it. A model without a known logo gets a neutral icon instead of a gap.

### Fixed
- **Custom Provider Addresses:** A pasted endpoint such as `/chat/completions` is cleaned up, `/v1` is added for the Anthropic format, and a name, address or model list the engine would refuse is caught before it is saved.
- **Newer Models on Custom Providers:** OpenAI's newer models no longer refuse to answer, and short messages no longer fail with the Anthropic format. Test finds out which settings a server accepts.
- **New Providers in an Open Chat:** A provider you just added can be picked in a chat that is already open. A message you send while the chat gets ready waits and goes to the model you picked.
- **A Default Model That Cannot Start:** When the default model has no working provider, a custom provider you add becomes the default, and so does a provider with a suggested model once you save its key. Removing the default provider switches to another connected provider that has a model.
- **Chats That Lost Their Provider:** A chat whose provider was changed or removed says so in plain words, and no longer shows "Opening task" forever.

## [0.1.41] - 2026-12-23

### Security
- **Update as soon as you can.** Some of Vouy's own tools could run commands in Ask and Auto mode without asking first. They now ask, and the card shows everything that will run.
- The computer tool no longer types into terminals.
- The iMessage bridge ignores plain text messages, whose sender can be faked.
- The personal server stays on this computer until you pair a device. Settings has a button that signs out all devices.
- Opening a folder no longer runs programs named in its git settings, links in a chat can't start programs, and updates only download over HTTPS.

### Added
- **New Glide:** A small panel at the top of the screen and a new cursor. Glide reads the names of buttons and fields instead of taking pictures, plans several steps at once and uses far fewer tokens. It asks before it sends or deletes, stops when you take the mouse, and never types a password. Press Escape twice to stop. The panel is also on Windows.
- **Whiteboard:** Vouy can see and edit the open board. There is an eraser, a delete button and a title you can change.
- **27 more providers**, including Pollinations, ModelScope and io.net with free use, and OpenAI with an API key.
- **GitHub Copilot Auto**, which picks a model your plan includes.
- **Memory:** Tell Vouy a rule and it remembers it for the project or for everything.
- **Review:** Pictures and other files without a text diff open in the viewer. Vouy can describe your changes, and it warns before committing files that look like secrets.
- Icons for many more file types.

### Fixed
- GitHub Copilot failed with "missing Editor-Version header".
- Opening a chat showed the home page for seconds first.
- The text cursor in message boxes is thin and blinks.
- "On this computer" lists only servers you have, and every provider has an icon.
- Committing after a deleted or renamed file failed.

## [0.1.40] - 2026-12-23

### Added
- **OpenCode CLI Provider:** Full OpenCode CLI bridge (`opencode acp` + `opencode models`) with automatic Windows/macOS/Linux `auth.json` detection and live login polling after `opencode auth login`.
- **Auto-Detect Local CLIs:** Signed-in local CLIs (`opencode`, `claude`, `agy`) are detected and connected automatically when no provider is configured yet.

### Fixed
- **Kimi Code & GitHub Copilot Auth:** Fixed `kimi-code` writing literal string headers into `settings.json` (which caused `X-Msh-Platform` validation errors), updated both `kimi-token` and `copilot-token` helpers to emit JSON, and added automatic startup repair for existing broken `settings.json` files.
- **OpenCode on Windows (#2):** Fixed OpenCode CLI auth detection and model discovery after `opencode auth login` completes on Windows.
- **Flush Window Layout:** Turned off the floating container gap by default (`float_panel: false`) and refined the concentric corner radius when enabled.

## [0.1.39] - 2026-12-22

### Added
- **Talk to Subagents:** Click a subagent to open its chat. Watch it work, send it a message while it is busy, answer its questions or stop it, all in the same view as the main chat.
- **24 New Tools:** Vouy can now read Word, Excel, PowerPoint and PDF files, look into CSV and SQLite files, find leaked keys and broken links, check a live site and its domain, convert images, make favicons, check colors, write release notes and more.
- **Dress Up Vouy:** Change the fur and clothes of Vouy on the home screen, pick a ready character, or hide it, in Settings > Appearance.
- **Slash & `$` Commands:** Over 30 `/` and `$` commands with inline highlighting in the message box, plus `/tide` to schedule recurring tasks directly from chat.
- **Profile, More Menu & Archive:** A compact profile menu with usage ring at the bottom of the sidebar, a customizable More menu with "Edit sidebar", custom project icons/images, and an Archive view to browse, restore, or delete archived tasks.
- **Redesigned Review, Crew & Tides:** Faster Review panel built for large repos, cleaner Crew chat with iMessage-style reactions, replies, headshots, task titles, and teammate rename/delete, plus a simpler Tides list.

### Changed
- **Faster, Lighter Agent:** Vouy takes a shorter path to the result and sends less with each step. It looks at a project once instead of file by file, and stops guessing when something hangs.
- **Better Bridges:** Claude Code and Antigravity bridges now stream text, thinking, tools, diffs, plans, and errors cleanly.
- **iCloud Folders:** Vouy notices when a project's files are only in iCloud, which used to make commands hang, and can download them.
- **Sharper Characters:** All furs, clothes and Crew members are drawn at a much higher resolution.
- **Less Memory:** The app and each running task use less memory.
- **Chat Edges & Window Frame:** Messages fade out softly under the title and above the message box, with a clean floating gap and concentric corners.
- **Checklists:** The plan Vouy makes for a task now shows as a checklist.

### Fixed
- **Windows:** Buttons that appear when you point at a message, a project or a task no longer vanish when you try to click them.
- **Windows and Linux:** The first setup now has window buttons.
- **Windows:** "Keep computer awake" and the attention sound now work. Notifications with an apostrophe show up, "Show in folder" opens the right place, and background commands with quotes run.
- **Windows:** Tides can run while Vouy is closed without administrator rights. If an update fails, Vouy opens again. Office previews show accents and other alphabets correctly, and Cursor projects can be imported.
- **Windows Installer:** It closes a running Vouy before installing, and uninstalling cleans up everything it added.

## [0.1.38] - 2026-12-22

### Fixed
- **Windows Corners:** The corners of the Vouy window are now clean and slightly less round on Windows.

## [0.1.37] - 2026-12-21

### Added
- **Desktop Pets:** A 3D friend on your desktop shows when Vouy is working and what it is doing. Click it to ask for something. Keep several, and choose each one's name, size and mood.
- **Wardrobe for Pets and Crew:** 12 fur colors and 21 pieces of clothing that mix freely, from crowns and wizard hats to scarves, capes and rain boots.
- **A New Crew:** Six 3D teammates pass a goal along: Scout, Maker, Critic, Tester, Writer and Keeper. Critic and Tester can send work back. Scout, Critic and Keeper can only read.
- **Crew Chat:** Talk to the team in one chat with typing, replies and reactions. Teammates can write first about work that really happened. You can turn that off.
- **Undo Any Turn:** Put your files back the way they were before a turn, with or without Git.
- **Tasks in Their Own Copy:** Run a task on its own branch in its own folder, then merge or remove it.
- **Side Panel Pages:** Open sheets, data files, whiteboards, documents, SVG designs and 3D models beside the chat. Vouy edits the same files.
- **Project Memory Page:** Read, edit and turn off what Vouy has learned.
- **Command List, Find in Task, Saved Prompts, Retry With Another Model and Chat Export.**
- **Photo and Video Viewer:** Click a photo or video in a chat to open it, and play videos inside the app.
- **More Providers:** 60 to choose from, and a better connection to an installed Claude Code or Antigravity.

### Changed
- **New Setup:** The first run introduces Vouy and the Crew, and shows each theme on a small copy of the app.
- **Cleaner Home:** The headline stays on one line when there is room, and the letter sky shows only on home and setup.
- **Quieter Header:** The Memory button moved out of the chat header. Memory is still in the side panel, the command list and Settings.
- **Icons** are outlined, and filled only for the page you are on.

### Fixed
- **Chat Titles:** Titles now work with every provider, show up while Vouy is still working, and no longer get stuck when a chat starts with "hi".
- **Windows:** Fixed "FileNotFound" and "workdir is not accepted" errors, along with paths, the shell and file edits.
- **Header Text** is no longer covered by the window buttons when a photo or video is open.

### Removed
- The web SDK and its examples.

## [0.1.36] - 2026-12-20

### Fixed
- **Hide Branch Selector Inside Active Tasks** (`app/src/view_chat.rs`): Only show the bottom-right Git branch selector on the new-task composer screen, keeping active conversation composers clean with no branch row underneath.

## [0.1.35] - 2026-12-20

### Added
- **First-Class `VOUY.md` Project Rules** (`src/builtins/context.zig`, `src/core/workspace/file_index.zig`): Discovers `VOUY.md` / `vouy.md` alongside `AGENTS.md` across global, workspace, and scoped rules with case-insensitive deduplication.
- **Compact `vouy.toon` Project Config** (`app/src/toon_config.rs`, `app/src/main.rs`, `app/src/app.rs`): Zero-dependency TOON config parser/serializer (`effort`, `model`, `branch`, `title`, `rules`) that automatically applies project effort defaults when opening or switching workspaces.
- **Persistent Thread Pinning** (`app/src/app.rs`, `app/src/view_sidebar.rs`): Pin/unpin threads from the right-click menu with SQLite persistence, top-of-project sorting, and a subtle borderless pin indicator.
- **Windows Authenticode Code-Signing CI Hook** (`.github/workflows/build.yml`): Optional `signtool.exe` signing for `vouy-app.exe` and `VouySetup.exe` when `WINDOWS_CERT_PFX` is configured in repository secrets.

### Fixed
- **Cursor-Anchored Right-Click Menus** (`app/src/app.rs`, `app/src/view_sidebar.rs`): Sidebar folder and thread context menus now open directly at the mouse cursor position, clamped safely inside the window viewport.
- **Delete Archived Threads** (`app/src/view_sidebar.rs`, `app/src/app.rs`): Added hover delete and right-click `"Unarchive"` / `"Delete"` actions for archived threads, cleaning up SQLite cache, pin/archive state, and session files.
- **Cross-Platform CLI Connection on Windows & Linux** (`app/src/integrations.rs`, `app/src/view_settings.rs`): Resolved `.exe`/`.cmd`/`.bat` and npm/bun/local paths on Windows/Linux and launched native Windows `cmd.exe` and Linux terminal emulators (`x-terminal-emulator`, `gnome-terminal`, `konsole`, `xfce4-terminal`, `kitty`, `alacritty`, `wezterm`, `xterm`) instead of macOS-only `osascript`.
- **Windows File Lock & Private ACL Hardening** (`app/src/config.rs`, `app/windows_acl.c`): Added best-effort Windows DACL tightening (`vouy_set_private_acl`) and retry/fallback handling for transient file-locking sharing violations during config saves.

## [0.1.34] - 2026-12-20

### Added
- **Right-Panel Git Commit UI** (`app/src/app.rs`, `app/src/view_right.rs`): Added a borderless pill commit message input + `Commit` button at the top of the Review tab that stages and commits changes with `Co-authored-by: Vouy <hello@vo.uy>` and displays live status feedback.
- **Collapsible Sub-Thread Dropdown Toggle** (`app/src/app.rs`, `app/src/view_sidebar.rs`): Added a compact chevron/count toggle (`⌄ N` / `› N`) on parent threads with child sub-threads so sub-tasks expand and collapse cleanly without stealing click navigation.
- **Persistent Drafts & Folder Collapse State** (`app/src/app.rs`, `app/src/view_sidebar.rs`): Restored unfinished composer drafts from SQLite on app startup and persisted open/closed project folder state (`collapsed_projects`) across restarts.

### Fixed
- **Windows `MissingLoginShell` Shell Execution Failure (P0)** (`src/core/terminal/shell_resolver.zig`, `src/core/terminal/shell_snapshot.zig`, `src/core/execution/command_runner.zig`): Added native `.powershell` (`powershell.exe -NoLogo -NoProfile -NonInteractive -Command`) support so Windows shell commands no longer fail with `MissingLoginShell`.
- **Oversized Effort/Reasoning Dropdown** (`app/src/ui/effort_slider.rs`, `app/src/view_chat.rs`): Tightened the model popover width, slider dimensions, and header row into a sleek, compact layout.
- **Telegram "Set up" Label When Running** (`app/src/view_extensions.rs`): Displayed a green `"Running"` status + `"Manage"` button when the Telegram bot is already active instead of `"Set up"`.

## [0.1.33] - 2026-12-20

### Added
- **Nested Sub-Agent Sub-Threads in Sidebar** (`app/src/threads.rs`, `app/src/view_sidebar.rs`): Captured child sub-agent sessions (`parent_id` / `parent`) and rendered clickable indented sub-thread rows under their parent thread with search support and live status indicators.
- **Multi-Model Sub-Agent Delegation Guidance** (`app/src/engine.rs`): Enabled parent agents to pass per-subagent `model` and `effort` overrides in `subagent` calls (fast/cheap models for research/linting, frontier models for architecture/review).

### Fixed
- **Global MCP Servers Not Loading in Desktop Chats & Tides (P0)** (`app/src/app.rs`, `app/src/tides.rs`): Sent `"_meta": {"vouy": {"profileMcpServers": true}}` on `session/new` and `session/load` so every MCP installed in `~/.vouy/mcp.json` is actually available to chats and Tides.
- **MCP OAuth Sign-In & Auth Status UI** (`app/src/view_extensions.rs`): Automatically chained OAuth login after adding HTTP/Connector MCP servers and distinguished `"Connected"` vs `"Sign in required"` states clearly.
- **Git Worktree Branch Checkout Error** (`app/src/app.rs`): Automatically retried `git checkout` with `--ignore-other-worktrees` when a branch like `main` is already checked out in another worktree.
- **Task Title Clobbering & Missing Threads** (`app/src/greet.rs`, `app/src/session.rs`, `app/src/app.rs`, `app/src/threads.rs`): Sanitized `session_info_update` titles via `greet::short_title`, prevented overwriting strong titles with weak ones, used `greet::is_weak_title` consistently for post-reply refinement, normalized paths in `insert_thread`, and narrowed internal-prompt filtering so valid `"You are ..."` user threads never disappear.
- **Windows MCP `npx`/`.cmd` Spawning, Console Flash & Installer Metadata** (`src/mcp/io/process.zig`, `app/src/view_extensions.rs`, `app/src/engine.rs`, `app/installer/vouy.iss`): Wrapped `.cmd`/`.bat`/`npx`/`npm`/`pnpm`/`yarn`/`bunx` via `cmd.exe /d /s /c` with `create_no_window = true` on Windows, replaced raw `Command::new` in `spawn_telegram_process` with `engine::silent_cmd`, preserved user `HOME` and appended `%APPDATA%\npm` to `PATH`, and added `VersionInfo` metadata to `vouy.iss`.

## [0.1.32] - 2026-12-20

### Added
- **Built-in Offscreen `preview_audit` Tool** (`app/apple/preview.swift`, `app/src/preview.rs`, `app/src/engine.rs`, `app/src/app.rs`): Native offscreen `WKWebView` visual self-review that captures desktop (`1440×900`) and mobile (`390×844`) PNGs, checks horizontal overflow, broken images, headings, loaded fonts, and console errors, and returns both screenshots inline via `contentType: "rich"`.
- **Full Claude Code Model Lineup & Effort Forwarding** (`app/src/cli_bridge.rs`, `app/src/config.rs`, `app/src/view_settings.rs`): Expanded Claude Code to all 13 models (`claude-opus-4-7`, `claude-opus-4-6`, `claude-sonnet-4-6`, `claude-opus-4-5`, `claude-sonnet-4-5`, `claude-haiku-4-5`, `claude-opus-4-1`, `claude-opus-4-0`, `claude-sonnet-4-0`, `claude-3-7-sonnet-latest`, plus `opus`/`sonnet`/`haiku` aliases), updated default to `claude-sonnet-4-6`, and forwarded `--effort` to both `claude` and `agy`.
- **Tide Rate-Limit Circuit Breaker** (`app/src/tides.rs`): Bounded headless Tide runs (`VOUY_MAX_AGENT_STEPS = 20`) and added exponential backoff after 3 consecutive `rate_limited` errors so background Tides never burn thousands of failed retries.

### Fixed
- **Live Thinking & Tool Calls in `agy` & `claude` CLI Bridges** (`app/src/cli_bridge.rs`): Switched `agy` from `--output-format text` to `--output-format stream-json`, streamed `thinking_delta`/`thinking` blocks and `tool_use`/`tool_result` progress into Vouy's collapsible Thought UI (`reasoning_content`), reset multi-turn delta tracking on `message_start`, and fixed double-prefixed model IDs (`claude-code/claude-code/...`).
- **macOS STT Early Cutoff & Pause-Reset Data Loss** (`app/apple/preview.swift`, `app/src/dictation.rs`): Preserved earlier spoken segments when `SFSpeechRecognizer` resets `formattedString` after a brief pause, added a 12-buffer PCM audio ring buffer replayed across task restarts, immediately restarted recognition on transient errors (`1110`, `216`, `203`, `209`, `301`) instead of waiting for loud audio, called `endAudio()` before cancelling, and guarded `dictation.rs` against shorter reset overwrites.
- **Usage & Token Bloat** (`app/src/usage.rs`, `src/core/compactor/window.zig`, `src/core/tooling/tool_result_limits.zig`): Excluded failed `rate_limited` retries from billable request counts, applied 90% prompt-cache read discounts (`cache_read_tokens`) in cost estimates, capped auto-compaction at 72K tokens max, and halved inline tool-result limits (`64KB` → `32KB`).

## [0.1.31] - 2026-12-20

### Added
- **Bottom-Right Git Branch Selector & `vouy/<branch>` Creation** (`app/src/app.rs`, `app/src/view_chat.rs`): Added a borderless Git branch selector chip on the bottom-right below the composer (`#chip-branch`) to switch local branches (including `main`) or create new `vouy/<slug>` branches locally without auto-pushing, with safe normalization (`vouy/vouy/...` and `voui/...` prevented).
- **Project-Aware Starter Ideas** (`app/src/app.rs`, `app/src/view_chat.rs`): Cached workspace fingerprinting (`Cargo.toml`, `build.zig`, `package.json`, `pyproject.toml`, `go.mod`, `Package.swift`, `wrangler.*`, `Dockerfile`, top-level directories, and recent `git log`) in background `refresh_git` so welcome ideas match the actual project instead of generic fallbacks.
- **Co-Author & Low-Token Small-Fix Fast-Path** (`src/builtins/system_prompt.md`): Enforced `Co-authored-by: Vouy <hello@vo.uy>` on agent commits, `vouy/<slug>` branch prefix without auto-push, and a concise small-fix fast-path to cut token waste and turnaround time.
- **Cross-Platform STT & TTS Fallbacks** (`app/src/linux_voice.rs`, `app/src/windows_dictation.rs`, `app/src/multimodal.rs`, `app/src/view_glide.rs`, `app/src/view_settings.rs`): Added PipeWire `pw-record` and `espeak-ng`/`spd-say` fallbacks on Linux, built-in Windows `System.Speech.Synthesis` TTS fallback + clean `"No microphone detected."` handling, fixed Linux Glide calling macOS HUD stubs, and wired Linux Settings voice installer buttons.

### Fixed
- **macOS No-Mic `SIGABRT` Crash** (`app/apple/preview.swift`, `app/apple/objc_try.m`, `app/build.rs`): Added CoreAudio default input device & channel checks, validated both `inputFormat(forBus: 0)` and `outputFormat(forBus: 0)`, wrapped `AVAudioEngine`/`installTap`/`removeTap` in an Objective-C `@try/@catch` bridge (`vouy_objc_try`), observed `.AVAudioEngineConfigurationChange` for mid-session disconnects, and removed the hard failure when on-device speech assets aren't installed.
- **Post-Task Typing Focus Loss / macOS Beep** (`app/src/ui/text_input.rs`, `app/src/app.rs`, `app/src/view_chat.rs`, `app/apple/preview.swift`): Focused `TextInput` explicitly on mouse down, added `#composer` click-to-focus, restored composer focus automatically after turn completion, sending, permission answers, thread switches, and menu closes, and restored `NSWindow.firstResponder` from `WKWebView` when hiding or destroying Browser Preview.

## [0.1.30] - 2026-12-19

### Added
- **Built-in Native Design & Anti-Slop Engine** (`app/src/design_tools.rs`, `app/src/engine.rs`, `app/src/app.rs`): Registered `font_pair_search`, `motion_preset`, `generate_icon_svg`, and `reference_search` natively inside `libvouy.tools` with zero external MCP setup required.
- **Built-in Design, Motion & Audit Skills** (`app/src/bundled_skills.rs`, `PACK_VERSION = "1.2.1"`): Added `vouy-design-motion`, `vouy-motion-lab`, `vouy-icon-craft`, and `vouy-ui-audit` — enforcing adaptive brand intensity (vivid, surreal collage, 3D, experimental, or editorial), rare foundry fonts (`Clash Display`, `Cabinet Grotesk`, `Switzer`, `Satoshi`, `Bricolage Grotesque`, `Big Shoulders Display`, `Fraunces`, `Instrument Serif`), bespoke geometric SVG icons, non-linear GPU-safe motion, and hard anti-AI-slop bans (no inner shadows, nested card borders, pill clusters, gradient-highlighted headline text, wide-tracked thin uppercase kickers, indicator dots, or Lucide icons).
- **Low-Token Design Rules in Core System Prompt** (`src/builtins/system_prompt.md`): Added a concise `# Design, motion, and anti-slop (UI work)` contract applied across all languages and frameworks (Web, Desktop, Mobile).
- **Universal Anti-AI-Slop Linter & MCP Wrapper** (`scripts/vouy-ui-lint.ts`, `scripts/vouy-design-mcp.ts`): Zero-dependency Bun linter scanning `html`, `css`, `scss`, `ts`, `tsx`, `js`, `jsx`, `vue`, `svelte`, `astro`, `swift`, `rs`, `dart`, and `kt`, plus a standalone stdio MCP wrapper for external agents.
- **Built-in Visual Self-Review Blueprint** (`docs/builtin-design-engine.md`): Documented the offscreen `preview_audit` pipeline using existing `libvouy.tools` + `contentType: "rich"` inline desktop/mobile PNG vision responses.
- **Built-in Cross-Device Skills Pack** (`app/src/bundled_skills.rs`): Bundled 7 version-managed skills installed non-destructively into `~/.vouy/skills/vouy-*` on startup and exposed through `bundled_skills::catalog()`:
  - `vouy-cross-device` — Native workflows across macOS, Windows, Linux, iOS Simulator, and remote hosts.
  - `vouy-office-suite` — Creating `.xlsx` spreadsheets (with formulas and charts), `.docx` reports, `.pptx` slide decks, and `.pdf` briefs for native preview and Folios.
  - `vouy-sites-builder` — End-to-end `/sites` workflow for building, live-previewing, verifying, and deploying responsive web pages.
  - `vouy-tides-automation` — Creating, scheduling, testing, and running recurring Tides automations with the native `tides` tool.
  - `vouy-attention-planner` — Breaking down projects, managing tasks, and maintaining notes in My Attention with the native `attention` tool.
  - `vouy-mcp-mastery` — Fast MCP server discovery and setup from LobeHub, Smithery, GitHub, and npm.
  - `vouy-deep-engineering` — Structured architecture, root-cause debugging, parallel verification, and refactoring.
- **Smart Task & Chat Title Refinement** (`app/src/greet.rs`): Added `smart_title(prompt, reply_hint)` to generate concise task titles immediately and refine generic prompts once the first assistant response arrives.
- **Cross-Platform Path Normalization & Project Cleanup** (`app/src/threads.rs`): Added `norm_path`, `is_hidden`, `forget`, and `delete_thread_row` for consistent sidebar project state across operating systems.
- **Launch & Promotion Playbook** (`docs/PROMOTION_PLAN.md`): Added a practical launch plan covering Hacker News, Reddit, X, Product Hunt, short-form demos, and launch-week rollout.

### Changed
- **Improved Task & Chat Title Generation** (`app/src/greet.rs`): Updated `short_title` to handle fenced code blocks, URLs (extracting hostnames), Unix/Windows file paths (extracting basenames), slash commands (`/sites`, `/plan`, `/goal`, `/forge`), `@mentions`, `$skills`, and multi-line prompts. Strips conversational filler while keeping action verbs, truncates cleanly at word boundaries up to 48 characters, and trims trailing prepositions and articles.
- **macOS Browser Preview Corners & Compositing** (`app/apple/preview.swift`): Switched `WKWebView` to opaque compositing (`drawsBackground = true`) with continuous 12px rounded corners (`cornerRadius = 12`, `masksToBounds = true`, `cornerCurve = .continuous`) matching the GPUI viewport and light/dark surface background colors.

### Fixed
- **Windows & Cross-Platform Sidebar Project Hiding/Deletion** (`app/src/threads.rs`): Normalized paths across `hidden`, `set_hidden`, `is_hidden`, `remember`, `forget`, `last_cwd`, `display_name`, and `build` (stripping `\\?\` / `\\?\UNC\`, converting `\` to `/`, normalizing drive-letter casing, and trimming trailing slashes) so hiding or removing a folder sticks reliably on Windows and never splits duplicate project groups.
- **Thread Deletion & Title Persistence** (`app/src/threads.rs`): Hardened `threads::delete` and `threads::persist_title` to create `~/.vouy/sessions/v2` when missing, open `index.jsonl` with `.create(true).append(true)`, ensure a trailing newline before appending, retry up to 5 times (50ms backoff) on Windows sharing violations, clear deleted threads from SQLite cache and archive state, and remove `~/.vouy/sessions/v2/<id>` best-effort.

## [0.1.28] - 2026-12-19

### Highlights
- Improved the CLI bridge, MCP marketplace browsing, Telegram bot integration, and mobile companion support.
- Refined the worked-steps dropdown, shimmer loading states, skills management, and marketplace layout.
- Added Crew Pets persistence and updated licensing notices across the desktop app, CLI, engine, and SDK.
- Fixed Windows session persistence, profile ACL inheritance, and staged file closing during session publication.
- Streamlined provider setup and first-launch onboarding.
