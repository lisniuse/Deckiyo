<p align="center">
  <img src="assets/deckiyo.svg" width="76" alt="Deckiyo logo">
</p>

<h1 align="center">Deckiyo</h1>

<p align="center">Formerly PilotDeck. Existing profiles in <code>~/.pilot-deck/</code> continue to work.</p>

<p align="center"><strong>A native desktop client for CodeWhale, Codex CLI, Claude Code and ACP agents</strong></p>

<p align="center">
  English · <a href="README.zh-CN.md">简体中文</a> ·
  <a href="https://github.com/lisniuse/Deckiyo/releases">Downloads</a> ·
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

Open a project, choose an agent in the composer and run independent conversations side by side. Deckiyo keeps the project tree, streaming replies and tool activity in one native window on Windows, macOS and Linux.

![Dark chat showing a release checklist, collapsed activity, numbered code and average output speed](docs/screenshots/chat-en.png)

## Choose an agent

Install and sign in to the CLI you want to use. Open **Settings → Agent backends** to check its executable, set a default model ID or choose the default for new chats. Windows users can select a native executable directly. A custom ACP program takes a JSON array of arguments and communicates over stdio. Choose only trusted programs and keep secrets out of arguments.

| Agent | Connection | Permissions |
| --- | --- | --- |
| CodeWhale | Native Runtime API with CLI fallback | Existing CodeWhale modes |
| Codex CLI | Local app-server | Read-only, workspace write with approval requests, or full access |
| Claude Code | Bidirectional stream JSON | Plan, accept edits, or bypass permissions |
| Jcode | Private ACP service per turn | Read-only, file edits, chat without tools, or full tools |
| Custom ACP | Agent Client Protocol v1 | Modes advertised by the connected session |

Switching agents in an existing chat opens a separate conversation in the same folder. Enable **Show native CLI history** separately for Codex, Claude Code or Jcode to include local transcripts. Imported entries stay read-only until you continue the conversation. Hiding an entry leaves the original file intact. A custom ACP server must support session loading to continue saved chats.

Use the model button in the composer to search models, enter a model ID or adjust reasoning effort. The slider follows the levels reported by the CLI. A custom ACP program can advertise choices when a session connects. Model and effort selections belong to the conversation.

For Codex CLI, Claude Code and Jcode, full access (YOLO) requires confirmation and resets when you leave the conversation. It can run commands and change files outside the project. Jcode uses tool lists. Read-only allows reading and searching, editing adds file changes, and full access uses the native full profile subject to Jcode restrictions. Tool lists do not restrict file paths.

Open a conversation and expand the completed activity to inspect tool calls. Deckiyo reads details on demand from matching native records, including its own conversations when library import is off. If the original file is missing, previously saved summaries remain available. Custom ACP has no common transcript format, so Deckiyo saves bounded, redacted tool excerpts in local history for new calls.

### Controls for the selected backend

- **Configuration** stores instructions, provider presets and model IDs per backend. Codex and Claude Code support compatible URLs with the key supplied through an environment variable. Jcode uses installed providers or named profiles. Custom ACP programs handle authentication themselves. Changing providers can send context to the new service.
- **Skills** can import a local SKILL.md or save instructions directly. Each enabled copy accompanies every request from Deckiyo. Native CLI skill directories remain independent.
- **MCP** manages stdio servers. Codex and Claude Code use per-process configuration. Jcode entries use a deckiyo_ prefix in its native mcp.json. To use file delivery with Jcode, register the tool and select full access for a trusted project. The embedded deckiyo_present tool accepts relative paths. The client verifies that a file is inside the workspace before offering to open it. Claude Code allows this specific read-only tool when enabled.
- **Scheduled tasks** for additional agents run only while Deckiyo is open, including in the tray. Choose a local time, weekdays, a minute interval or one run. Missed runs are skipped. A dedicated chat retains each task's context. Codex and Jcode use read-only mode. Claude uses plan mode. Custom ACP agents use their own policy. A task can incur provider charges.
- **Background processes** lists active Deckiyo CLI turns and CodeWhale jobs. Stopping a turn targets the owned process group. Detached programs and unrelated system processes are excluded.
- **Temporary chats** use ephemeral requests for Codex and Claude Code. Earlier text is supplied from memory, so these chats have no persistent CLI thread. Jcode gets a disposable home in the temporary workspace and may need environment credentials. Custom ACP programs cannot guarantee cleanup and do not offer this option. Temporary chat cleanup does not delete provider logs.

CodeWhale retains its original runtime and management controls. The CodeWhale-specific instructions below describe that backend.

Developers can run python scripts/test-agents.py followed by codex, claude or jcode and the absolute CLI path. The test uses an isolated profile and a loopback model. Set DECKIYO_TEST_MCP to the absolute release executable path to include delivery.

## Performance

Deckiyo uses Rust and CPUI to render the interface directly on the CPU. The desktop client ships as one executable with embedded icons, themes and translations. It starts without a WebView or a separate JavaScript runtime. CodeWhale discovery, history scanning and update checks run in the background.

Long chats, the sidebar, search results and the turn navigator render only the rows near the viewport. Deckiyo reads local history in the background. It keeps prompts and replies searchable in memory, skips unchanged CodeWhale files on refresh and loads tool results and reasoning when you open a session. It keeps detailed snapshots of up to four recently opened external sessions.

Run `cargo test --release --locked tests::long_chat_performance -- --exact --ignored --nocapture` to measure offscreen rendering of a synthetic 500-turn chat with Markdown and code blocks.

| Windows x64 development snapshot (release profile) | Measured result |
| --- | ---: |
| Executable size | **13.07 MiB** |
| Time to a visible main window | **156 ms** median |
| Idle working set | **31.45 MiB** median |

<details>
<summary>How we measured it</summary>

We measured an earlier development build of 0.2.0 on Windows 11 Pro (build 26300) with a Ryzen 7 9800X3D. We discarded one warm-up launch, then ran 10 launches in an isolated profile with empty history, no CodeWhale process and automatic checks disabled. We timed process launch until the main window became visible and sampled the working set five seconds later. Startup ranged from 141 to 169 ms. These measurements cover the desktop app alone. Model response time depends on the provider, network and task.

To reproduce the measurement, build in release mode and run [the benchmark](scripts/measure-windows.ps1) in PowerShell 7 on Windows.

```powershell
pwsh -NoProfile -File ./scripts/measure-windows.ps1
```

</details>

## Get started

| Platform | Intel or AMD x64 | ARM64 |
| --- | --- | --- |
| Windows | windows-x64.zip | windows-arm64.zip |
| Linux | linux-x64.tar.gz | linux-arm64.tar.gz |
| macOS | macos-universal.tar.gz | macos-universal.tar.gz |

Choose the release file ending in the name above. Windows and Linux ARM64 builds start with 0.2.1. If you previously ran an x64 copy under emulation, switch to the native ARM64 package manually once. Automatic updates follow the installed executable's architecture. Both Mac architectures share one download.

1. Download the build for your platform from [Deckiyo releases](https://github.com/lisniuse/Deckiyo/releases) or [build from source](#build-from-source).
2. Install [CodeWhale](https://github.com/codewhale-hq/CodeWhale/releases). Deckiyo looks for the executable on your `PATH` and in common installation folders. If it cannot find it, open **Settings → CodeWhale** to download CodeWhale or select the installed program. Save the path.
3. Open **Settings → General → Providers & models** to check your provider and model. Changes saved here update CodeWhale's own configuration. Enter an API key for a supported provider or use credentials already available to CodeWhale.
4. Pick a project folder in the title bar. Start in **Read only** and ask, “Where does this project load its configuration?” Expand the tool calls to inspect the files CodeWhale read.

Deckiyo ships as a single executable for each platform. CodeWhale runs in the background. This build was tested with CodeWhale `0.10.5`. Existing CodeWhale users can keep their configuration and credentials.

![Light theme with recent chats grouped by project and the model selector beside Send](docs/screenshots/home-en.png)

## Working with an agent

| Task | How to do it |
| --- | --- |
| Run another task in parallel | Select **New chat** or press **Ctrl + N** while an answer streams. Each chat runs one turn at a time. Use the sidebar to follow active chats and unread replies. |
| Attach files and screenshots | Drop files on the message box, press **Ctrl + V** (**Command + V** on macOS) or select the paperclip. Remove an item with **×**. Images require a vision-capable model. Other files require file tools. |
| Copy a message or check the time | Copy your own message below its bubble. Hover over a reply for the local completion date and time. When usage and timing are available, the footer shows average output tokens per second for the whole turn, including reasoning and tool waits. |
| Resume a conversation | Open **Pinned**, **Projects** or **Recent**. Select a session to reopen its workspace and continue with its session ID. |
| Review a long answer | Follow the streaming Markdown, expand tool calls or available reasoning, and use the marks beside the chat to jump between turns. |
| Change models | Click the model beside Send. Choose a model and adjust reasoning effort. The ∞ button selects CodeWhale's **Auto** mode. Effort is remembered per chat until you reset it to the default. Temporary chats keep this setting in memory only. |
| Correct a running request | Click the pencil below your message to stop the task and return the prompt to the editor. Existing draft text stays below it. |
| Inspect changes | Open the receipt in the chat header for a summary of files changed, approvals, failures, and token usage. |
| Check your setup | Open **Configuration** and select **Check config** to review credential and endpoint issues. |
| Keep working in the background | Close the window and choose **Minimize to tray**. Change a remembered choice under **Settings → General**. |

Press **Enter** to send and **Shift + Enter** for a new line. Use **Ctrl + N** for a new chat, **Ctrl + K** to search, **Ctrl + O** to open a folder, and **Ctrl + ,** for settings. On macOS use **Command** in place of Ctrl.

Drafts stay in memory while you switch chats. Stop and withdraw apply to the current conversation. Chats that share a workspace can overwrite each other's edits to the same files.

Click a sent attachment to view it. Files link to their original location. Deckiyo keeps pasted screenshots for saved chats under `~/.pilot-deck/attachments/sent/` until you remove the chat. Temporary chats do not keep a permanent copy.

When editing a provider, **API protocol** applies to all models on that route. Custom endpoints offer Chat Completions, Responses, Anthropic Messages and Gemini GenerateContent. Built-in routes control their own available protocols.

For a custom provider, click **Add models** and enter one ID or paste a list separated by newlines, commas or semicolons. Choose **Add to list**, click a row to select the default, then save the provider. Deckiyo writes the list to CodeWhale's `custom_models` and shows the models in the chat picker for that provider.

Open **Advanced settings** to set a provider context window or override it for specific model IDs. You can also configure authentication, routing, HTTP headers and transport security. CodeWhale stores custom headers in plain text. Save the connection, then click **Test model** or the play button beside a model to check it without switching providers. A live check can incur a small charge or wake a local model.

### Open delivered files

When CodeWhale reports workspace files through its `present` tool, Deckiyo shows them beneath the reply, including in saved chats and scheduled reports. Click a card to open the file in the default application on your system. Right-click to open its folder or copy the full path. For programs and shortcuts, Deckiyo opens the folder so you can inspect the file first. The cards point to the original files. Save any temporary workspace files you want to keep before quitting.

![Delivered Markdown and CSV files with the default app, containing folder and copy path actions](docs/screenshots/deliverables-en.png)

## Choose a workspace

Open **New chat** to choose how to work.

- **Work outside a project** creates a separate folder under `~/.pilot-deck/workspace/` and keeps it across launches.
- **New temporary chat** creates a disposable folder there. Quitting removes the folder, its files and matching CodeWhale session snapshots. Minimizing to the tray keeps it available. After a crash Deckiyo retries cleanup at launch. Shared engine logs and provider records may remain.
- **New chat in a folder** lets you search previous folders by name or path, or browse for another one.

Right-click a folder or chat to pin or unpin it. Each sidebar section collapses independently. **Recent** lists all unpinned chats by latest activity, including chats in pinned projects. Pinning a temporary chat does not extend its lifetime.

Drop a folder anywhere in the main window to add it under **Projects** without sending a message. Select an empty folder to start a chat there. Right-click a folder in **Projects** or **Pinned** and choose **New chat** to start a conversation there. The same menu can open the folder in your file manager or terminal. Add one or more trusted editor names and executables under **Settings → Editors**. Each gets its own menu item and receives the selected folder as one argument. For the current workspace, use the folder menu on the right of the title bar to open the same file manager, terminal or editor.

| Choose where to start a chat | Open the current workspace |
| --- | --- |
| ![New chat menu with a standalone workspace, temporary chat and folder picker](docs/screenshots/newchat-en.png) | ![Title bar folder menu with the file manager, terminal, VS Code and Zed](docs/screenshots/workspace-en.png) |

Click the down arrow above the composer to jump back to the newest message and resume following the reply. A moving highlight marks active reasoning and tool calls. A temporary status line appears while the CodeWhale service reports context compaction.

Expand a successful image read to see a thumbnail from the current workspace. Click it or a sent image attachment to zoom and pan in Deckiyo. The preview reads the current local file, which can change after the tool call.

Replies show progress updates, visible reasoning and tool calls in the order CodeWhale reports them. Reasoning sections start collapsed with only the heading visible. Expand a live section to follow new text. Scroll up to pause and return to the bottom to resume. When the turn finishes, the progress details collapse into a single elapsed-time row above the final reply. Click it to revisit the steps and expand individual groups of calls. When you reopen a chat, Deckiyo uses the original CodeWhale messages to restore this order. Internal tool status updates stay out of the conversation and search results.

## Find a conversation

Press **Ctrl + K** (**Command + K** on macOS) to search titles, workspace paths, prompts and replies locally. Hover over a result or use **↑** and **↓** to preview the latest matching exchange. Click a result or press **Enter** to jump to that exchange. Matches on the title or path alone open at the latest reply. **Esc** closes search and keeps your draft.

![Project groups, matching snippets and a Markdown conversation preview](docs/screenshots/search-en.png)

Launching Deckiyo again with the same profile brings the existing window forward, including from the tray. Your workspace and unsent draft stay in place.

## Global instructions

Open **Settings → Global instructions** to edit `~/.codewhale/AGENTS.md`. Saving for the first time creates the file. Project rules take priority when instructions conflict. Under **Extra files**, select trusted instruction files and arrange their load order. Saving updates the top-level `instructions` array in CodeWhale's own `config.toml`. Removing a reference keeps the file.

Save each tab separately. After saving, restart the CodeWhale service when idle and start a new chat. **Built-in prompt** shows a read-only copy of the base, language and output rules bundled with CodeWhale 0.10.5. Individual chats can include additional instructions and runtime context.

## Output and retries

Under **Settings → CodeWhale → Output and retries**, the per-request limit defaults to 512K (524,288 tokens). Enter a positive integer to override it or clear the field to restore 512K. Existing custom limits are preserved. The allowance includes reasoning. The provider and context window may reduce it. Deckiyo passes the override to CodeWhale processes it starts.

Enable **Retry at the output limit** to retry an exhausted response with no answer or tool call. The retry count also applies to reasoning-only responses. It defaults to 2 and accepts 0 to disable retries. Both settings update the shared CodeWhale configuration. Retries can incur additional charges. Save the settings and restart the local service when idle, or wait for its next launch.

![Example output settings with a 131072-token limit and one retry](docs/screenshots/output-en.png)

## Manage CodeWhale from chat

Try “Schedule a weekday project summary. Ask me which time and what to include.” A model with tool support can ask questions, wait for your choices or text, and continue the same turn. Switch chats without losing answers. Skip a question to continue without that answer, or stop the turn to cancel.

Deckiyo supplies four management tools in memory with each interactive turn. You can schedule work, manage skills, manage MCP servers, and set up providers, protocols and models. The model can request limited listings such as names, IDs, activation states and scheduling rules. Review and confirm each change in Deckiyo, including in YOLO mode. Enter keys only in the masked provider field. Ordinary answers are sent to the model and can be kept in CodeWhale history. A provider change applies to new chats.

Interactive turns use the authenticated local CodeWhale service. Chat only keeps file and terminal tools off. Basic chat remains available without the service and for turns that need one-time access to copies of external files. Send management requests separately in those cases. Switching chats or opening a management page reuses the running service.

## Skills, MCP and scheduled tasks

Under **Configuration → Settings → Extensions**, turn on **Scan only CodeWhale skill directories** to skip automatic discovery in shared folders such as `~/.agents/skills`, Claude, Cursor and OpenCode. CodeWhale keeps its global and project skills and any explicit `skills_dir`. This setting is off by default. Click **Apply**, confirm, then restart the local service when idle or wait for the next launch. No skill files are removed.

![Skill discovery switch in Extensions](docs/screenshots/skill-scan-en.png)

- **Skills** keeps global skills available across projects and shows project skills from the current folder. CodeWhale can install project skills only in the workspace where the service started. In another folder, preview the project files or select it under **Settings → CodeWhale** for the next service start. Offline, you can still search and read local skills. Search by folder path or click the path on a skill card to open its folder.
- **MCP servers** lets you add HTTP, SSE and local stdio servers, test connections, browse tools and enable or remove servers. Changes go directly to CodeWhale. Supply an environment variable name for bearer authentication.
- **Scheduled tasks** lists all workspaces and supports one-time, hourly, daily, weekly and cron schedules. New tasks start paused unless you enable them. You can edit, pause, resume, run once or review past runs.

New schedules default to a dedicated conversation that keeps context across runs. You can also use an eligible current chat or start fresh each time. Existing schedules keep their original destination until you change it. In the sidebar, open a task to read its latest successful result and ask follow-up questions. Run history shows up to 30 runs with Markdown replies when available.

Each schedule keeps its own working directory. A task created in a temporary chat uses a persistent directory under `~/.pilot-deck/schedules/` for that chat. Check the folder before confirming. Closing the chat does not remove the task or its output. Temporary files are not copied over.

Deckiyo starts the local CodeWhale service automatically for interactive chats, skill management and schedules. It uses an authenticated loopback connection. **Enabled schedules may run and incur provider charges.** Under **Settings → CodeWhale**, check the service, retry a failed connection or disable automatic startup. MCP management and offline skill browsing work independently. Keep Deckiyo in the tray for background scheduling. Quitting stops the service started by Deckiyo.

In **Schedules**, select **Ask each time** or **Auto-approve (full access)** for a dedicated or fresh chat. Only enable automatic approval for trusted tasks. It can run code or modify files without a prompt. Linked chats keep their own permissions. The shield in the title bar opens pending approvals. A missed run can wait for your decision, run once automatically or be skipped. A manual retry starts a new run and may incur charges.

Under **Settings → General → Task notifications**, choose a desktop banner and sound independently. Automatic alerts are silent while Deckiyo has focus. In the background, the banner shows a preview of the submitted message. Click it to return to that chat. Banners default to on and sounds to off. Linux sound playback requires a system audio player such as `canberra-gtk-play`, `pw-play` or `paplay`.

Fenced code blocks have line numbers and theme-aware syntax colors for common languages. Copying a block copies only the code.

## Manage background processes

The server icon in the title bar lists running AI background processes managed by the current CodeWhale service. Jump to a conversation, open or copy a local address, or confirm stopping a job and its children. Ports are hints from launch arguments or program output. Detached processes outside CodeWhale's job list are not shown.

![Background processes in the title bar showing two local servers, their ports and stop controls](docs/screenshots/jobs-en.png)

## Make it yours

Choose a light and a dark theme from 16 built-in palettes. Switch between them in the title bar. English is the default for new installations. Switch to Simplified Chinese in **Settings → General → Language**.

| General settings | Appearance |
| --- | --- |
| ![General settings with language, permissions, providers and notifications](docs/screenshots/settings-en.png) | ![Eight light and eight dark theme previews](docs/screenshots/themes-en.png) |

Choose separate fonts and sizes for the interface, chat text and code blocks in **Settings → Appearance → Fonts and sizes**. Search installed fonts by name. Sizes apply immediately, and a preview shows your choices before you restart to load the new families. Inline code uses the code font at the surrounding text size.

![Separate font families and sizes for the interface, chat and code, with a preview](docs/screenshots/fonts-en.png)

On normal exit Deckiyo remembers the window size, position, maximized state, sidebar, last page, saved chat and reading position in `~/.pilot-deck/window.json`. Wayland controls window placement. Temporary chats, drafts, confirmation dialogs and execution permissions are excluded. No message is resent.

## Startup and updates

**Upgrading from PilotDeck 0.2.3 or earlier?** The old updater checks the previous repository URL. For the first upgrade, download the [Deckiyo release](https://github.com/lisniuse/Deckiyo/releases/latest) for your platform. Wait for active tasks to finish, quit PilotDeck from the tray and launch the new executable. Keep `~/.pilot-deck/`. If the executable path changes, update your shortcuts and re-enable launch at login if you used it.

- **Settings → General → Launch Deckiyo at login** starts the app for your account only. It is off by default. Keep the executable in a stable location.
- **Settings → About** shows the running version and checks GitHub for a newer stable release. Automatic checks run at startup and every 24 hours while the app stays open. You can disable them and still check manually.
- **Install updates automatically** is off by default. If enabled, Deckiyo downloads the matching archive, checks its size and SHA-256 digest against the GitHub release metadata, and replaces the executable. The new version starts on your next launch. Active chats keep running. If the app directory is read-only, use the release page for manual installation.
- **Settings → CodeWhale** checks the engine version. Deckiyo's updater leaves the engine unchanged.

![Deckiyo version, automatic checks and installation controls](docs/screenshots/updates-en.png)

## Permissions and local data

New installations start in **Read only**. Set a default under **Settings → General** or change it for the current chat in the composer.

> [!WARNING]
> **Full access (YOLO)** skips approvals and disables the CodeWhale sandbox. It can run commands and change files outside the workspace with your account privileges. Setting it as the default applies it to new and resumed chats across all projects.

- Deckiyo stores preferences, plaintext chat history, and local titles under `~/.pilot-deck/`. Keep this directory private. Files read by tools may be sent to your configured model provider.
- Renaming and removing recent chats affects Deckiyo's local view. Removing a folder from this list leaves its files and the original CodeWhale sessions intact.
- Withdrawing a message stops the current task. It cannot undo completed actions or erase content already saved or sent by CodeWhale.

## Build from source

Install stable Rust with Cargo and Git. Windows builds require MSVC and the Windows SDK. On macOS install Xcode Command Line Tools. Linux needs a desktop session with X11 or Wayland and system fonts. Tray support depends on a StatusNotifier host.

```sh
git clone https://github.com/lisniuse/Deckiyo.git
cd Deckiyo
cargo build --release --locked
```

Run `target/release/deckiyo.exe` on Windows or `target/release/deckiyo` on macOS and Linux. You can pass a workspace directory as the first argument.

See [Contributing](CONTRIBUTING.md) for tests, [Security](SECURITY.md) for private reporting, and the [changelog](CHANGELOG.md) for release notes.

## License and credits

Deckiyo is an independent project licensed under [GPL-3.0-or-later](LICENSE). It uses [CPUI](https://github.com/DEEIX-AI/cpui) for native rendering and adapts the built-in palettes from [Winc](https://github.com/DEEIX-AI/Winc). See [NOTICE](NOTICE) and the [third-party licenses](licenses/). [CodeWhale](https://github.com/codewhale-hq/CodeWhale) is maintained and distributed separately.
