<p align="center">
  <img src="assets/deckiyo.svg" width="76" alt="Deckiyo logo">
</p>

<h1 align="center">Deckiyo</h1>

<p align="center">Formerly PilotDeck. Existing profiles in <code>~/.pilot-deck/</code> continue to work.</p>

<p align="center"><strong>A native desktop client for CodeWhale, Codex CLI, Claude Code, Jcode, Antigravity CLI, OpenCode, Pi, Muse Code and custom ACP agents</strong></p>

<p align="center">
  English · <a href="README.zh-CN.md">简体中文</a> ·
  <a href="https://github.com/lisniuse/Deckiyo/releases">Downloads</a> ·
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

Run two agents side by side in the same project. Ask one to fix a bug, have another review the change, and decide exactly what context to share between them. Deckiyo runs on Windows, macOS and Linux.

![CodeWhale fixes stale search results while Codex CLI suggests regression tests](docs/screenshots/split-en.png)

*All screenshots use sample projects and conversations. The sections below describe this branch. See the [release notes](https://github.com/lisniuse/Deckiyo/releases) for the features in each download.*

## Choose an agent

Open **Settings → Agent backends** and choose an agent from the second sidebar. Each backend groups its settings under **Chats**, **Executable and connection**, **Output and retries** and **Local service**. You can edit one agent while chatting with another. Changing the default backend affects new chats. Existing chats stay with their original agent.

![Per-agent preferences with CodeWhale selected](docs/screenshots/backends-en.png)

| Agent | Connection | Permissions |
| --- | --- | --- |
| CodeWhale | Native Runtime API with CLI fallback | Read only, allow edits, chat only, or full access |
| Codex CLI | Local app-server | Read-only, workspace write with approval requests, or full access |
| Claude Code | Bidirectional stream JSON | Plan, accept edits, or bypass permissions |
| Jcode | Private ACP service per turn | Read-only, file edits, chat without tools, or full tools |
| Antigravity CLI | Built-in ACP connection through `agy` | Plan, accept edits or full access |
| OpenCode | Built-in ACP connection through `opencode` | Plan, build or build with automatic approval |
| Pi | Native JSONL RPC via `pi --mode rpc` | Read only, edit, chat only or full access |
| Muse Code | Built-in ACP for version 1.4.25 or later | Ask as needed or full access. Both modes can write files |
| Custom ACP | Agent Client Protocol v1 | Modes advertised by the connected session |

The sidebar and conversation search show only the active backend. Pins, project counts and recent chats update when you switch. Folders added manually remain available across backends. Switching agents opens a new chat in the same folder. Use **Hand off to agent** to share a selection of the conversation. Each backend and folder has its own unsent draft and attachments. Enable **Show native CLI history** separately for Codex, Claude Code, Jcode, Antigravity CLI, OpenCode, Pi or Muse Code to include local transcripts. For Antigravity and OpenCode, Deckiyo fetches a list of sessions first and loads messages and tool calls when you open a chat. If loading fails, select **Reload chat**. Your draft stays in place until the history is available. Importing a transcript leaves it untouched. Continuing or rewinding a chat can change the backend's history. Hiding an entry leaves the original file intact. A custom ACP server must support session loading to continue saved chats.

Use the model button in the composer to search models or adjust reasoning effort. For Codex CLI, Claude Code and Jcode, Deckiyo checks CLI sign-in and API key status before listing models. Jcode lists a separate row for each provider of a model. Select a row to save both the model and its provider for this conversation. Hover to see the authentication method. In the Jcode picker, Deckiyo hides OpenCode Zen models marked `-free` and `big-pickle` because Zen restricts those models to the OpenCode client. Select a different model manually if a saved chat used one of them. Jcode provider detection checks Antigravity sign-in with the local CLI. If an older chat saved only a model ID with multiple providers, choose a row before sending. Custom ACP sessions supply their own available models. The list does not test billing, quotas or per-model access by sending prompts. The slider follows the levels reported by the CLI. Model and effort selections belong to the conversation.

**Antigravity CLI and OpenCode** use the CLI's own sign-in and provider settings. Install the CLI and sign in, then choose it under **Settings → Agent backends**. If detection fails, browse to the executable. The initial model list comes from `agy models` or `opencode models`. Deckiyo checks sign-in or configured providers, groups OpenCode models by provider and keeps a short-lived cache in memory. A disposable session requests reasoning options before your first message. The connected chat confirms its own supported settings. OpenCode uses IDs such as `provider/model`. Test the ACP connection to verify the handshake without sending a prompt.

Set **Default permissions** separately for each built-in backend. A choice in the composer lasts until you leave that chat. Saved defaults, including full access (YOLO), survive restarts. Review [how permissions work](#permissions-and-local-data) before enabling it.

Image-only prompts keep their own turn in imported history. Imported images appear as a placeholder and count. Existing Deckiyo attachment links remain available.

Open a conversation and expand the completed activity to inspect tool calls. Deckiyo reads details on demand from matching native records, including its own conversations when library import is off. If the original file is missing, previously saved summaries remain available. For Antigravity, OpenCode, Pi, Muse Code and custom ACP chats, Deckiyo saves bounded, redacted tool excerpts in local history for new calls.

**Muse Code** uses your CLI sign-in. Detect the executable under **Settings → Agent backends → Muse Code**, test the ACP connection and choose a model. Its default **Ask as needed** mode can write files, including during delegated and scheduled work. Choose a trusted directory. [Read the setup and permission guide](docs/agent-updates.md).

### Set up Pi

![Pi chat showing how to prevent stale search results with a TypeScript request ID check](docs/screenshots/pi-chat-en.png)

*The model `studio/coder` in this example is fictional.*

Install [Pi](https://pi.dev/) and sign in through its CLI. Choose a version that emits the `agent_settled` RPC event. Deckiyo was tested with Pi 1.10.0. On Windows you can select the native executable or the npm `pi.cmd` launcher. Deckiyo resolves the launcher to Node and the Pi entry point.

1. Open **Settings → Agent backends → Pi**. Check that Pi is detected and choose **Default permissions**.
2. Open **Providers & models** and select **Load models**. Pick a model from the Pi catalog and select **Save**. Loading the list sends no prompt.
3. To verify access, select **Test model**, check the selected model and confirm with **Run test**. This sends a short request from an empty folder. **It may incur charges** and Pi may keep a test session.

| Pi settings | Model test confirmation |
| --- | --- |
| ![Pi detected with read-only access selected](docs/screenshots/pi-settings-en.png) | ![Pi model list and confirmation before sending a test request](docs/screenshots/pi-presets-en.png) |

In a chat, select the model name beside **Send** to switch models or adjust reasoning effort. Pi supplies the available levels. Deckiyo saves your choices for that chat.

![Pi model picker with four sample models and reasoning effort set to Medium](docs/screenshots/pi-model-en.png)

Enable **Show native CLI history in the sidebar** to open the current branch of a Pi JSONL session and continue it. Temporary chats use `--no-session` and pass previous messages as text from memory.

**File access depends on the tools Pi enables.** Pi provides no OS sandbox. Read-only access can read files outside the project, and edit access can also write there. Both modes disable shell commands, extensions and MCP. **Chat only** disables all tools. Full access enables the configured Pi tools, extensions, MCP servers and the optional Deckiyo delivery tool. Project resources that require trust stay disabled.

### Configure and test a backend

Under **Executable and connection**, select a trusted executable and sign in to the CLI separately. For custom ACP, supply a JSON array of launch arguments and keep secrets out of it. CodeWhale uses its local service. Deckiyo starts each other backend on demand. For these agents, set the handshake timeout under **Output and retries** (60 seconds by default) and stop a running turn under **Local service**. Leave output and retry fields blank to inherit the CLI settings.

Saving **Global instructions** for CodeWhale updates its own files. For other backends, Deckiyo saves instructions separately and includes them in future requests to the selected agent. Instructions and enabled skill text, including skill tags, share a 24,000-byte limit per backend.

In **Providers & models**, each external backend supports multiple presets. Paste up to 512 model IDs per preset, separated by newlines, commas or semicolons, then choose a default model. Enable one preset at a time or turn it off to restore the backend default. If the destination changes or an older chat has no saved provider, Deckiyo asks before sending its history to the selected service. Cancel to keep your draft. If the ACP executable or its arguments changed, restore the previous connection or start a new chat.

| Backend | Provider and model settings | Output and retries |
| --- | --- | --- |
| CodeWhale | Saves providers, credentials and models to CodeWhale's own configuration | Per-request generation limit and retries for exhausted or reasoning-only replies |
| Codex CLI | CLI account or a Responses API endpoint | Tool output limit. HTTP and stream retries apply only to custom providers configured in Deckiyo |
| Claude Code | CLI account or an Anthropic Messages endpoint | Generation limit and request retries |
| Jcode | Existing provider ID or `profile:name`. Jcode manages credentials | Generation limit for Anthropic, OpenAI, OpenRouter and Bedrock, retry count and maximum backoff |
| Antigravity CLI, OpenCode, Pi and Muse Code | Named model presets. The CLI manages credentials and routing | Handshake timeout only |
| Custom ACP | Named model presets. The ACP program handles authentication and routing | Handshake timeout only. The server controls output and retries |

For custom Codex CLI and Claude Code endpoints, enter a trusted HTTPS URL and the **name** of the environment variable holding the key. Loopback addresses also accept HTTP. Leave both fields blank to use the CLI account. For a custom endpoint, enter model IDs for that endpoint. The picker distinguishes unverified entries and successful tests. Failed models stay in settings for retesting. Returning a different model ID may indicate an alias and leaves the requested ID unverified.

To check a saved Codex, Claude Code, Jcode, Antigravity, OpenCode, Pi or Muse Code preset without activating it, select **Test model**, choose a model and confirm with **Run test**. Only then does Deckiyo send a short prompt from an empty folder. **The provider may charge for this request**, and the CLI may retain a test session. **Test ACP connection** checks only the protocol handshake. It sends no prompt and cannot verify model access.

![Testing a saved Claude Code preset with a choice of two example models](docs/screenshots/agent-models-en.png)

### Controls for the selected backend

- **Skills** can import a local SKILL.md or save instructions directly. Each enabled copy accompanies every request from Deckiyo. Native CLI skill directories remain independent.
- **MCP** manages stdio servers. For Antigravity, OpenCode, Pi and Muse Code, **Read native MCP configuration** displays the configured server names and enabled state. The native configuration stays under CLI control. Codex and Claude Code use per-process configuration. Jcode entries use a deckiyo_ prefix in its native mcp.json. To use file delivery with Jcode, register the tool and select full access for a trusted project. The embedded deckiyo_present tool accepts relative paths. The client verifies that a file is inside the workspace before offering to open it. Claude Code allows this specific read-only tool when enabled.
- **Scheduled tasks** have their own backend selector. Choose a backend beside the page title to see its tasks or create a task for that CLI. Changing the chat backend leaves saved tasks unchanged. Changing a local task to a different local backend starts a separate conversation on its next run. When moving between CodeWhale and the local scheduler, an existing daily or weekday schedule with one permanent folder opens as a paused copy. Pause the original before enabling the copy.
- **Background tasks** appear in the activity timeline when the backend reports them. Expand the elapsed time to inspect individual results. A task without a final status stays unconfirmed. When a backend supports stopping a child task independently, the details panel offers a confirmation step.
- **Antigravity and OpenCode activity.** Deckiyo displays reported child sessions, tool activity and compaction events. When an OpenCode shell starts in the background, the launch and the shell have independent states. Missing exit reports remain unconfirmed.
- **Jcode task queries.** In read-only and edit modes, Deckiyo shares the IDs and last known states of up to 32 recent tasks from the current chat. Jcode groups listing, cancelling and cleanup under the same `bg` tool, so it stays disabled in these modes. If Jcode blocks an automatic list request after a reply, Deckiyo keeps the answer and shows a diagnostic when it can verify the system follow-up. Other failures remain visible.
- **Local scheduling** for additional agents runs only while Deckiyo is open, including in the tray. Choose a local time, weekdays, a minute interval or one run. Each task keeps its provider, model, folder and chat. If the binding changes or an older task lacks it, review the task, choose **Use current settings**, and save to start a new chat. A custom ACP agent without session loading starts a new chat each time. The most recent missed run stays on the task card with a reason. Choose **Run once** or **Skip this run**. Deckiyo never automatically replays missed requests. Codex, Jcode and Pi use read-only mode. Claude Code, Antigravity and OpenCode use plan mode. Muse Code uses **Ask as needed**, which can write files. Custom ACP agents use their own policy. If a local task requires interactive approval or an answer, Deckiyo stops the run and records the reason. If the configured destination changes, review and rebind the task before running it again. A task can incur provider charges.
- **Background processes** lists active Deckiyo CLI turns and CodeWhale jobs. Stopping a turn targets the owned process group. Detached programs and unrelated system processes are excluded.
- **Temporary chats** use ephemeral requests for Codex, Claude Code, Pi and Muse Code. Earlier text is supplied from memory, so these chats have no persistent CLI thread. Jcode uses a disposable home. For named profiles, the selected connection settings are copied without credentials. The child receives the key through its environment. Temporary profiles with extra headers or extra body fields are blocked. Anthropic-compatible Jcode profiles support Bearer and x-api-key authentication. Antigravity uses a private CLI data directory. OpenCode uses a separate database. Deckiyo removes these stores on exit and retries interrupted cleanup at startup. File-based logins or custom settings may be unavailable inside an isolated Antigravity profile. Custom ACP does not offer temporary chats. Temporary chat cleanup does not delete provider logs.

CodeWhale retains its original runtime and management controls. The CodeWhale-specific instructions below describe that backend.

Developers can run `python scripts/test-agents.py` followed by `codex`, `claude` or `jcode` and the absolute CLI path. The test uses an isolated profile and a loopback model. Set `DECKIYO_TEST_MCP` to the absolute release executable path to include delivery. Run `python scripts/test-builtin-acp.py agy <executable>` for an isolated handshake or `python scripts/test-builtin-acp.py opencode <executable>` to verify two local turns, history reload, native rewind, temporary storage and cleanup.

## Performance

Deckiyo uses Rust and CPUI to render the interface directly on the CPU. The desktop client ships as one executable with embedded icons, themes and translations. It starts without a WebView or a separate JavaScript runtime. CodeWhale discovery, history scanning and update checks run in the background.

Long chats, the sidebar, search results and the turn navigator render only the rows near the viewport. Deckiyo reads local history in the background. It keeps prompts and replies searchable in memory, skips unchanged CodeWhale files on refresh and loads tool results and reasoning when you open a session. It keeps detailed snapshots of up to four recently opened external sessions.

Run `cargo test --release --locked tests::long_chat_performance -- --exact --ignored --nocapture` to measure offscreen rendering of a synthetic 500-turn chat with Markdown and code blocks.

| Windows x64 development snapshot (release profile) | Measured result |
| --- | ---: |
| Executable size | **25.08 MiB** |
| Time to a visible main window | **142.94 ms** median |
| Idle working set | **36.38 MiB** median |
| Offscreen scrolling in a 500-turn chat | **0.58 ms** median, **0.86 ms** p95 |

<details>
<summary>How we measured it</summary>

On December 27, 2026, we tested a release build of this branch on Windows 11 Pro (build 26300) with a Ryzen 7 9800X3D. We discarded one warm-up and timed 10 launches with an isolated profile, empty history, automatic checks off and the CodeWhale service disabled. Time from process start to the visible window ranged from 139.20 to 170.49 ms. We sampled the working set five seconds after the window appeared. The 500-turn offscreen test above measures scrolling. These measurements exclude agent processes, model inference and network latency.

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
2. Install the CLI you want to use and sign in. Under **Settings → Agent backends**, choose the backend, check its executable and save the path if needed. For [CodeWhale](https://github.com/codewhale-hq/CodeWhale/releases), Deckiyo searches your `PATH` and common installation folders.
3. Check **Providers & models** for that backend. You can use existing credentials or [set up a provider](#configure-and-test-a-backend).
4. Pick a project folder in the title bar. Start with read-only access where available and ask, “Where does this project load its configuration?” Expand the tool calls to inspect the files the agent read.

Deckiyo ships as one executable per platform. Install each agent separately. Existing CodeWhale users can keep their configuration and credentials.

![Light theme with a project tree, recent chats and the model selector beside Send](docs/screenshots/home-en.png)

## Working with an agent

Select **Worked for 12s** in this CodeWhale chat to see how the agent put together the release checklist.

![Dark chat showing a release checklist, collapsed activity, numbered code and average output speed](docs/screenshots/chat-en.png)

| Task | How to do it |
| --- | --- |
| Run another task in parallel | Select **New chat** or press **Ctrl + N** while an answer streams. Each chat runs one turn at a time. Use the sidebar to follow active chats and unread replies. |
| Attach files and screenshots | Drop files on the message box, press **Ctrl + V** (**Command + V** on macOS) or select the paperclip. Remove an item with **×**. Images require a vision-capable model. Other files require file tools. |
| Copy a message or check the time | Copy your own message below its bubble. Hover over a reply for the local completion date and time. When usage and timing are available, the footer shows average output tokens per second for the whole turn, including reasoning and tool waits. |
| Resume a conversation | Open **Pinned**, **Projects** or **Recent**. Select a session to reopen its workspace and continue with its session ID. |
| Review a long answer | Follow the streaming Markdown, expand tool calls or available reasoning, and use the marks beside the chat to jump between turns. |
| Change models | Click the model beside Send. Choose a model and adjust reasoning effort. The ∞ button selects CodeWhale's **Auto** mode. Effort is remembered per chat until you reset it to the default. Temporary chats keep this setting in memory only. |
| Correct a running request | Click the pencil below the latest message to stop the task. Review the rewind options for a follow-up. |
| Edit or rewind a completed turn | Click the pencil or curved arrow below a user message. The preview includes the selected message and all later turns. |
| Inspect changes | Open the receipt in the chat header for a summary of files changed, approvals, failures, and token usage. |
| Check your setup | Open **Configuration** and select **Check config** to review credential and endpoint issues. |
| Keep working in the background | Close the window and choose **Minimize to tray**. Change a remembered choice under **Settings → General**. |

By default, press **Enter** to send and **Shift + Enter** for a new line. In **Settings → Keyboard shortcuts**, choose **Ctrl + Enter** or **Shift + Enter** to send instead. The page shows the matching shortcuts for line breaks and live instructions. Use **Ctrl + N** for a new chat, **Ctrl + K** to search chats, **Ctrl + O** to open a folder and **Ctrl + ,** for settings. On macOS use **Command** in place of Ctrl.

### Split a chat, hand off work and recover from interruptions

- In the title bar, open **Chat layout** to split the view horizontally or vertically. You can also right-click a chat and choose **Open on the right** or **Open below**. Drag the divider to resize. Narrow windows stack the panes. Click either composer to switch focus. Each pane keeps its own draft, attachments and reading position. **Ctrl + Shift + T** reopens a recently closed view. Closing a view leaves the conversation and its running tasks intact. The shortcut cannot restore deleted chats.
- Choose **Hand off to agent** in the title bar or a chat's context menu. Pick a backend and model. Include the initial goal and recent turns, excerpts of earlier user instructions with recent progress, the full conversation text or your own notes. You can include relative paths of changed files. The editable preview is limited to 64 KiB. Excerpts mark omissions. For longer transcripts, choose excerpts or write a shorter note. Remove sensitive material before confirming. The original conversation and draft stay available, with links between the two chats.
- The selected provider receives the preview. Attachments, tool output and permissions do not transfer automatically. Check the target folder and permission mode, especially when the new agent can write files.

![Review the handoff text, target model, folder and permissions before sharing with Claude Code](docs/screenshots/handoff-en.png)

**If you hit a quota**, Codex and Claude can report a reset time. In eligible saved chats, choose **Continue at reset** and confirm one request. Leave Deckiyo running or reopen it within 24 hours after the reset. The continuation uses read-only or plan mode, may incur a charge and leaves queued messages paused. Cancel it in the chat, or disable continuations in **Settings → General → Chats** to clear all approvals. With an empty queue, switching models on either agent's quota card affects only the next message.

**For other interruptions**, the recovery card offers actions such as continuing generation, adjusting output limits, compacting context, starting a new chat or checking provider settings. Expand **Error details** to inspect the diagnostic. Enable **Suggest a follow-up** in **Settings → General → Chats** for optional local suggestions. Selecting one fills the draft. Suggestions default to off.

Click the bell to open the **Agent workspace**. The inbox counts requests for your attention separately from unread replies. An orange question mark means the agent needs an answer. A shield means it needs approval, a clock marks an upcoming quota reset and a red alert marks a failure. Click the count beside a collapsed project to go straight to a waiting chat.

Expand a chat with child tasks in the sidebar or open **Background tasks and subagents**. Inspect the reported assignment, model, steps, tools, duration and results. A token count appears only when Deckiyo can attribute it to that task. Labels distinguish totals, snapshots and partial counts. For supported Codex, Claude, CodeWhale Runtime and OpenCode jobs, confirm a stop in the task details. Only verified child jobs offer this control. The parent chat stays active.

![Agent workspace with an interrupted session and grouped tasks](docs/screenshots/inbox-en.png)

![Context usage, task progress and backend capabilities](docs/screenshots/workspace-en.png)

### Work on a running conversation

- Use your send shortcut during a turn to queue a follow-up with its attachments. Drag a queue item or use its arrow buttons to reorder it. Pause, edit, delete or combine compatible messages. Delivery pauses after an error, a stop or a restart. Check the selected permissions before resuming.
- Press **Ctrl + Enter** by default, or **Ctrl + Shift + Enter** if **Ctrl + Enter** is your send shortcut, to send an additional text instruction to an active CodeWhale Runtime or Codex turn. With an empty draft, this sends the first queued text. An unconfirmed instruction stays available for manual review. Check the conversation before retrying.
- Type **@** after a space or at the start of a draft to reference a workspace file or folder. Use **Ctrl+F** or **Command+F** to search the current conversation. The reply controls let you quote an answer or create a branch through that answer.
- Click the pencil on an attached image or open a chat image and choose **Annotate**. Click to place a numbered pin or drag a rectangle. Add notes, then attach the marked copy to your draft. The source image stays unchanged.
- A task checklist appears above the composer when the agent reports steps. Click the ring next to the model for usage and MCP details. Supported saved CodeWhale Runtime, Codex, Pi and Muse Code sessions offer manual compaction, which can consume model tokens.

- Expand a long question to review the full prompt and context while you answer.
- **Usage and limits** groups recorded inputs, outputs and known USD costs by agent, model, project or date. Quotas depend on backend reports. An optional DeepSeek balance check sends the environment's DEEPSEEK_API_KEY to the official DeepSeek endpoint only when you choose it.

Non-temporary drafts and queues are saved locally as plain text in `~/.pilot-deck/drafts.json`. Pasted images are archived under the profile. Files selected on disk remain linked to their paths. Keep this folder private.

### Review and parallel work

A file card below a reply shows edits attributed to that turn's verified checkpoint. Expand a file to see its diff. Open **Review changes** and click a line number or drag across several lines to add a comment. Collect feedback in the chat draft and review it before sending. Each chat keeps separate comments. A confirmed restore is available only when the checkpoint and current files still match.

**Review changes** can also compare the whole workspace against Git HEAD. The heading identifies the source. A workspace diff may include your own edits and changes by other people.

**Branches and team** creates a separate conversation with retained text up to a completed reply. The original keeps running. Side branches omit prior tool results and attachments and accept up to 64 KiB of retained text. To delegate, enter separate assignments and start them together. Each built-in backend gets only its assignment in a new session. Deckiyo requests read-only or plan mode where available. Muse Code uses **Ask as needed** and may write files. The custom ACP endpoint controls its own permissions and is excluded. Collect the results in the parent draft and review them before submitting.

**Git worktrees** creates a branch from HEAD in `~/.pilot-deck/worktrees/`. Uncommitted changes stay in the original checkout. The list shows the branch, commit and number of changed files when available. Open separate worktrees for concurrent edits. The panel supports confirmed fast-forward merges into a clean workspace and removal of clean, merged worktrees. Removal keeps the Git branch.

To initialize a worktree, create `.worktreeinclude` at the repository root using `.gitignore` patterns. For example, list `.env.local` and `config/dev.local.json` on separate lines. Preview the matches and choose the files to copy. Deckiyo accepts up to 512 regular files totaling 32 MiB. Both checkouts must ignore the selected files. Existing files are never overwritten. **Check for secrets before copying.** Handle these local copies before removing the worktree.

Before merging or removing a worktree, Deckiyo rechecks both paths, branches, commits and file contents. It checks for hidden edits on files marked `assume-unchanged` or `skip-worktree` and blocks the action if it cannot establish a safe state.

### GitHub pull requests

Install and sign in to the GitHub CLI (`gh`). In a repository with a single standard GitHub.com `origin`, open **Agent workspace → GitHub PRs**. Browse PRs, inspect CI checks and diffs, comment, approve or request changes. You can create a PR or draft PR from an already pushed branch. Writes and merges require confirmation and a fresh check of the target. Deckiyo never pushes your branch automatically.

![Review a pull request, its files, checks and comments in the GitHub PR panel](docs/screenshots/pull-request-en.png)

Click a sent attachment to view it. Files link to their original location. Deckiyo keeps pasted screenshots for saved chats under `~/.pilot-deck/attachments/sent/` until you remove the chat. Temporary chats do not keep a permanent copy.

### Rewind a conversation

**Chat only** is the default. The selected prompt and available attachments return to the composer above any unsent draft. Review the draft before sending. **Edit this message** keeps the original conversation by default. Scheduled chats always keep their original branch.

![Rewind options with a preview of affected files](docs/screenshots/rewind-en.png)

| Backend | What happens when you rewind |
| --- | --- |
| CodeWhale | Runtime creates a branch before the selected turn. With a verified patch preview it can restore files. |
| Codex CLI | The app server rewinds the original thread or forks at the previous turn when you keep the original. |
| Claude Code | The next send forks at the verified ID of the previous assistant reply. |
| Jcode | A private daemon rewinds a copy of a closed session. Deckiyo checks the retained messages and replaces the unchanged original atomically. Keeping the original uses a new session with retained text. |
| OpenCode | For a matching OpenCode 2 export, Deckiyo imports a new session containing only the retained turns and verifies it. The source remains intact. Unsupported formats use retained text. |
| Pi | Deckiyo verifies the active branch, then asks Pi to fork before the selected user message. The original session remains intact. |
| Antigravity CLI, Muse Code and custom ACP | The next send starts a new session with the retained user and assistant text. |

The preview identifies the method. A new session can also be used for interrupted or unsupported histories. It carries up to 64 KiB of retained text, consumes context tokens and omits previous tools and attachments. Rewinding to the first message starts with empty context. If a branch replaces the original in the sidebar, the original backend record remains available. A failed history check stops a native rewind.

Choose **Chat and files** or **Files only** to review the paths, then confirm the restore separately. All branches share the files in the workspace. A restore can delete newly created files. Deckiyo refuses conflicting edits. External agents need a matching local checkpoint for each affected turn. Only successful, verifiable structured changes to eligible UTF-8 files are covered. Earlier chats, shell commands, external effects and temporary sessions have no local restore guarantee.

Deckiyo saves checkpoint data for external agents in `~/.pilot-deck/rewind-files/` with up to 128 records and a 128 MiB budget. Records may contain prior file text. Keep the directory private. After an interruption, Deckiyo finishes saving a confirmed result locally or asks you to check the outcome before another rewind. It never repeats an uncertain backend operation.

### CodeWhale provider settings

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
| ![New chat menu with a standalone workspace, temporary chat and folder picker](docs/screenshots/newchat-en.png) | ![Title bar folder menu with the file manager, terminal, VS Code and Zed](docs/screenshots/folder-menu-en.png) |

Click the down arrow above the composer to jump back to the newest message and resume following the reply. A moving highlight marks active reasoning and tool calls. A temporary status line appears while the CodeWhale service reports context compaction.

Expand a successful image read to see a thumbnail from the current workspace. Click it or a sent image attachment to zoom and pan in Deckiyo. The preview reads the current local file, which can change after the tool call.

Replies show progress updates, visible reasoning and tool calls in the order CodeWhale reports them. Reasoning sections start collapsed with only the heading visible. Expand a live section to follow new text. Scroll up to pause and return to the bottom to resume. When the turn finishes, the progress details collapse into a single elapsed-time row above the final reply. Click it to revisit the steps and expand individual groups of calls. When you reopen a chat, Deckiyo uses the original CodeWhale messages to restore this order. Internal tool status updates stay out of the conversation and search results.

## Find a conversation

Press **Ctrl + F** to search the focused conversation. Matches include questions, replies, live instructions, reasoning summaries shared by the backend, tool names and arguments, command output, code and errors. Press **Enter** or **Shift + Enter** to move between matches. Deckiyo expands and highlights the matching content. **Esc** restores the previous disclosure state.

Press **Ctrl + K** (**Command + K** on macOS) to search titles, workspace paths, prompts and replies locally. Hover over a result or use **↑** and **↓** to preview the latest matching exchange. Click a result or press **Enter** to jump to that exchange. Matches on the title or path alone open at the latest reply. **Esc** closes search and keeps your draft.

![Project groups, matching snippets and a Markdown conversation preview](docs/screenshots/search-en.png)

Launching Deckiyo again with the same profile brings the existing window forward, including from the tray. Your workspace and unsent draft stay in place.

## Global instructions

Open **Settings → Agent backends → CodeWhale → Global instructions** to edit `~/.codewhale/AGENTS.md`. Saving for the first time creates the file. Project rules take priority when instructions conflict. Under **Extra files**, select trusted instruction files and arrange their load order. Saving updates the top-level `instructions` array in CodeWhale's own `config.toml`. Removing a reference keeps the file.

Save each tab separately. After saving, restart the CodeWhale service when idle and start a new chat. **Built-in prompt** shows a read-only copy of the base, language and output rules bundled with CodeWhale 0.10.5. Individual chats can include additional instructions and runtime context.

## Output and retries

Under **Settings → Agent backends → CodeWhale → Output and retries**, the per-request limit defaults to 512K (524,288 tokens). Enter a positive integer to override it or clear the field to restore 512K. Existing custom limits are preserved. The allowance includes reasoning. The provider and context window may reduce it. Deckiyo passes the override to CodeWhale processes it starts.

Enable **Retry at the output limit** to retry an exhausted response with no answer or tool call. The retry count also applies to reasoning-only responses. It defaults to 2 and accepts 0 to disable retries. Both settings update the shared CodeWhale configuration. Retries can incur additional charges. Save the settings and restart the local service when idle, or wait for its next launch.

![Example output settings with a 131072-token limit and one retry](docs/screenshots/output-en.png)

## Manage CodeWhale from chat

Try “Schedule a weekday project summary. Ask me which time and what to include.” A model with tool support can ask questions, wait for your choices or text, and continue the same turn. Switch chats without losing answers. Skip a question to continue without that answer, or stop the turn to cancel.

Deckiyo supplies four management tools in memory with each interactive turn. You can schedule work, manage skills, manage MCP servers, and set up providers, protocols and models. The model can request limited listings such as names, IDs, activation states and scheduling rules. Review and confirm each change in Deckiyo, including in YOLO mode. Enter keys only in the masked provider field. Ordinary answers are sent to the model and can be kept in CodeWhale history. A provider change applies to new chats.

Interactive turns use the authenticated local CodeWhale service. Chat only keeps file and terminal tools off. Basic chat remains available without the service and for turns that need one-time access to copies of external files. Send management requests separately in those cases. Switching chats or opening a management page reuses the running service.

## Skills, MCP and scheduled tasks

Under **Configuration → Settings → Extensions**, turn on **Scan only CodeWhale skill directories** to skip automatic discovery in shared folders such as `~/.agents/skills`, Claude, Cursor and OpenCode. CodeWhale keeps its global and project skills and any explicit `skills_dir`. This setting is off by default. Click **Apply**, confirm, then restart the local service when idle or wait for the next launch. No skill files are removed.

![Skill discovery switch in Extensions](docs/screenshots/skill-scan-en.png)

- **Skills** keeps global skills available across projects and shows project skills from the current folder. CodeWhale can install project skills only in the workspace where the service started. In another folder, preview the project files or select it under **Settings → Agent backends → CodeWhale** for the next service start. Offline, you can still search and read local skills. Search by folder path or click the path on a skill card to open its folder.
- **MCP servers** lets you add HTTP, SSE and local stdio servers, test connections, browse tools and enable or remove servers. Changes go directly to CodeWhale. Supply an environment variable name for bearer authentication.
- **Scheduled tasks** lists all workspaces and supports one-time, hourly, daily, weekly and cron schedules. New tasks start paused unless you enable them. You can edit, pause, resume, run once or review past runs.

Runs are grouped by task and date, with the latest result visible first. Expand an older run and jump to its conversation when available. CodeWhale lists the most recent 30 runs. For other backends, only turns marked by the scheduler count as runs. Older tasks without markers keep the previous run time and linked conversation.

New CodeWhale schedules default to a dedicated conversation that keeps context across runs. You can also use an eligible current chat or start fresh each time. Existing schedules keep their original destination until you change it. In the sidebar, open a task to read its latest successful result and ask follow-up questions. Run history shows up to 30 runs with Markdown replies when available.

Each schedule keeps its own working directory. A task created in a temporary chat uses a persistent directory under `~/.pilot-deck/schedules/` for that chat. Check the folder before confirming. Closing the chat does not remove the task or its output. Temporary files are not copied over.

Deckiyo starts the local CodeWhale service automatically for interactive chats, skill management and schedules. It uses an authenticated loopback connection. **Enabled schedules may run and incur provider charges.** Under **Settings → Agent backends → CodeWhale**, check the service, retry a failed connection or disable automatic startup. MCP management and offline skill browsing work independently. Keep Deckiyo in the tray for background scheduling. Quitting stops the service started by Deckiyo.

In **Schedules**, select **Ask each time** or **Auto-approve (full access)** for a dedicated or fresh chat. Only enable automatic approval for trusted tasks. It can run code or modify files without a prompt. Linked chats keep their own permissions. The shield in the title bar opens pending approvals. A missed run can wait for your decision, run once automatically or be skipped. A manual retry starts a new run and may incur charges.

Under **Settings → General → Task notifications**, choose a desktop banner and sound independently. Automatic alerts are silent while Deckiyo has focus. In the background, the banner shows a preview of the submitted message. Click it to return to that chat. Banners default to on and sounds to off. Linux sound playback requires a system audio player such as `canberra-gtk-play`, `pw-play` or `paplay`.

Fenced code blocks have line numbers and theme-aware syntax colors for common languages. Copying a block copies only the code.

## Manage background processes

The server icon in the title bar lists active CLI turns started by Deckiyo and background jobs managed by the current CodeWhale service. You can jump to the source chat or stop a task. For CodeWhale jobs, open or copy a local address or confirm stopping the job and its children. Ports are hints from launch arguments or program output. Detached and unrelated processes are excluded.

![Background processes in the title bar showing two local servers, their ports and stop controls](docs/screenshots/jobs-en.png)

## Make it yours

Choose a light and a dark theme from 16 built-in palettes. Switch between them in the title bar. English is the default for new installations. Switch to Simplified Chinese in **Settings → General → Language**.

| General settings | Appearance |
| --- | --- |
| ![General settings with language, notifications and window behavior](docs/screenshots/settings-en.png) | ![Eight light and eight dark theme previews](docs/screenshots/themes-en.png) |

Choose separate fonts and sizes for the interface, chat text and code blocks in **Settings → Appearance → Fonts and sizes**. Search installed fonts by name. Sizes apply immediately, and a preview shows your choices before you restart to load the new families. Inline code uses the code font at the surrounding text size.

![Separate font families and sizes for the interface, chat and code, with a preview](docs/screenshots/fonts-en.png)

On normal exit Deckiyo saves window size, position, maximized state, sidebar, page, persistent chats, split orientation, divider position and reading positions in `~/.pilot-deck/window.json`. Wayland controls window placement. Ordinary drafts live separately in `drafts.json`. Temporary chats, confirmation dialogs and temporary permission overrides are excluded. Approved quota continuations and schedules follow their own run rules.

## Startup and updates

**Upgrading from PilotDeck 0.2.3 or earlier?** The old updater checks the previous repository URL. For the first upgrade, download the [Deckiyo release](https://github.com/lisniuse/Deckiyo/releases/latest) for your platform. Wait for active tasks to finish, quit PilotDeck from the tray and launch the new executable. Keep `~/.pilot-deck/`. If the executable path changes, update your shortcuts and re-enable launch at login if you used it.

- **Settings → General → Launch Deckiyo at login** starts the app for your account only. It is off by default. Keep the executable in a stable location.
- **Settings → About** shows the running version and checks GitHub for a newer stable release. Automatic checks run at startup and every 24 hours while the app stays open. You can disable them and still check manually.
- **Install updates automatically** is off by default. If enabled, Deckiyo downloads the matching archive, checks its size and SHA-256 digest against the GitHub release metadata, and replaces the executable. The new version starts on your next launch. Active chats keep running. If the app directory is read-only, use the release page for manual installation.
- In **Settings → Agent backends → Executable and connection**, choose daily checks separately for each of the eight built-in CLIs. Idle installation requires a verified source that accepts an exact target version. Both switches default to off. Updaters that choose the final version require confirmation each time. CodeWhale and Jcode offer checks and official upgrade guidance. Custom ACP supports manual checks of the installed version. See [CLI update policies](docs/agent-updates.md).

![Per-CLI daily checks and idle installation controls](docs/screenshots/cli-updates-en.png)

![Deckiyo version, automatic checks and installation controls](docs/screenshots/updates-en.png)

## Permissions and local data

In **Settings → Agent backends**, select an agent and save its default permissions under **Chats**. CodeWhale, Codex CLI, Jcode and Pi start in **Read only**. Claude Code, Antigravity CLI and OpenCode start in **Plan**. Muse Code starts in **Ask as needed** and has no read-only sandbox. Custom ACP controls its own permissions and may act without asking Deckiyo.

Confirming **Allow edits** or **Full access (YOLO)** as a default applies it across all workspaces for that backend, including resumed chats. A running turn keeps its current permissions. Scheduled tasks keep their own rules. To change permissions temporarily, use the composer. Leaving the chat restores the saved default.

> [!WARNING]
> **Full access (YOLO)** can run commands and change files outside the workspace with your account privileges. CodeWhale skips approvals and disables its sandbox. Codex requests full access, and Claude Code requests permission bypass. Jcode uses its full tool profile and Deckiyo approves individual tool requests automatically. Antigravity receives `--dangerously-skip-permissions`. OpenCode uses Build mode and Deckiyo approves individual permission requests once. Muse Code requests unrestricted permissions. Questions still require an answer. Each CLI can enforce additional restrictions.

Jcode limits read-only mode to reading, listing and searching. Allowing edits adds file changes. These tool lists do not restrict file paths.

- Deckiyo stores preferences, plaintext chat history, and local titles under `~/.pilot-deck/`. Keep this directory private. Files read by tools may be sent to your configured model provider.
- Renaming and removing recent chats affects Deckiyo's local view. Removing a folder from this list leaves its files and the original CodeWhale sessions intact.
- Stopping a task leaves existing file changes in place. Rewinding cannot recall content already sent to a provider or reverse external actions.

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
