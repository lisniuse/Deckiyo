# Changelog

## [0.4.0](https://github.com/lisniuse/Deckiyo/releases/tag/v0.4.0) — 2026-12-27

- Open two conversations side by side or stacked. Resize the panes, switch between independent drafts and restore the layout after restarting. Reopen a closed chat view with Ctrl + Shift + T or Command + Shift + T.
- Hand work to another agent in the same folder. Review and edit the text, model, permissions and optional paths before sharing. Keep both conversations linked.
- Recover from interrupted turns with actions specific to the failure. For eligible Codex and Claude chats, switch models for one message or confirm one read-only or plan-mode continuation after a reported quota reset.
- Track child tasks and pending questions in the sidebar. Inspect reported usage and stop a verified child task independently when supported. Group scheduled runs by date.
- Search inside collapsed tool output, reasoning summaries and code. Choose a send shortcut, expand long questions, keep image loading from shifting the chat and optionally show local follow-up suggestions.
- Review verified changes below a reply, comment across multiple lines and restore matching files. Use an authenticated GitHub CLI to review, create and merge pull requests after confirmation.
- Recheck both Git worktrees before merging or removing them, including hidden edits. Use `.worktreeinclude` to preview and copy selected files ignored by both checkouts.
- Add Muse Code via ACP and improve Jcode reasoning options and incremental history imports. Configure daily CLI checks per backend and optional idle updates for verified installations that support exact target versions.

## [0.3.1](https://github.com/lisniuse/Deckiyo/releases/tag/v0.3.1) — 2026-12-24

- Add Pi as a built-in backend via native RPC. Select available models and thinking levels, set permissions, test models and check the CLI version.
- Import the active branch of Pi sessions, resume conversations and fork before a selected message. Keep sessions with the same Pi ID separate across workspaces.
- Confirm provider changes before sending conversation history. Keep temporary Pi chats in memory across turns without reporting a missing session ID.
- Support images, tool activity, follow-ups, context compaction and scheduled tasks in Pi. Full access also enables configured MCP services and optional file delivery.

## [0.3.0](https://github.com/lisniuse/Deckiyo/releases/tag/v0.3.0) — 2026-12-23

- Add Antigravity CLI and OpenCode as built-in backends. Choose models, reasoning levels and permissions where supported, check CLI versions and inspect native MCP settings.
- Load conversation history and tool activity from each CLI. Show which backend is loading, keep drafts during retries and track background commands until an exit result arrives.
- Use both backends in temporary chats, scheduled tasks and team workspaces. Check changes to provider settings before resuming a scheduled task.
- Rewind supported OpenCode 2 conversations into a new session while preserving the original. Antigravity and incompatible exports use the retained conversation text.
- Keep Jcode replies visible when automatic background checks are denied.

## [0.2.6](https://github.com/lisniuse/Deckiyo/releases/tag/v0.2.6) — 2026-12-22

- Choose CodeWhale, Codex CLI, Claude Code, Jcode or a custom ACP agent. Keep settings, permissions, history, drafts and model choices separate for each backend.
- Manage approvals and interrupted conversations in the activity inbox. Search background tasks by workspace and conversation, inspect reported steps and jump to the source message.
- Queue follow-ups, review usage and context, branch conversations, compare file changes, leave line comments and work in separate Git worktrees. Rewind options depend on the backend and available checkpoints.
- Choose a backend for scheduled tasks. Local schedules for additional agents run while Deckiyo is open, including in the tray. CodeWhale retains its native scheduler.
- Refresh English and Simplified Chinese guides, screenshots and agent icon notices.

## [0.2.5](https://github.com/lisniuse/Deckiyo/releases/tag/v0.2.5) — 2026-12-21

- Show files delivered by the CodeWhale `present` tool below replies in live chats, history and scheduled reports. Open files with the system default app, open the containing folder or copy their paths.
- Add a skill discovery switch under Configuration → Settings → Extensions. Keep CodeWhale skills and explicit `skills_dir` paths while skipping shared directories. Restart the local service when idle to apply.
- Refresh English and Chinese documentation and screenshots.

## [0.2.4](https://github.com/lisniuse/Deckiyo/releases/tag/v0.2.4) — 2026-12-20

- Introduce the Deckiyo name, a split D icon and a matching abstract welcome graphic. Keep the existing profile in `~/.pilot-deck/`. Download this release manually when upgrading from PilotDeck. Future updates use the Deckiyo repository.
- Configure tool approvals and missed runs for each schedule. Review pending tool calls from the title bar, handle missed occurrences, inspect failures and retry a task.
- Check for active background work before quitting, stopping the service or switching executables.
- Keep internal tool status messages out of restored chats and search results. Rejoin cached replies split by these messages when the original snapshot confirms the match.
- Soften active reasoning and tool animations, combine the workspace menu icon and refresh screenshots in both guides.

## [0.2.3](https://github.com/lisniuse/Deckiyo/releases/tag/v0.2.3) — 2026-12-20

- Add model IDs individually or in batches to a custom provider, choose a default and switch between saved models in chat.
- Configure provider authentication, routing, headers, transport security and per-model context windows. Test a model through CodeWhale without changing the active provider.
- Edit global AGENTS.md, manage additional instruction files in load order and inspect the bundled CodeWhale 0.10.5 prompt in Settings.
- Open the current workspace in a file manager, terminal or configured editor from the title bar.

## [0.2.2](https://github.com/lisniuse/Deckiyo/releases/tag/v0.2.2) — 2026-12-20

- Preview workspace images from successful read calls and open sent images in a built-in viewer with zoom, pan and fit-to-window controls.
- Keep reasoning sections collapsed until opened. Highlight active reasoning and tool calls, show context compaction progress and jump back to the latest message with one click.
- Improve the visibility of hovered menu items in dark themes.
- Open Settings during a conversation. Changes that would interrupt active work can be applied once all chats are idle.
- Default the requested output allowance to 512K (524,288 tokens) when no limit is configured. Existing custom values are preserved. The engine, model and available context can impose lower limits.
- Explain CodeWhale cost reconciliation failures when saving a session. Keep the original diagnostic and recover image references from matching runtime records when available.

## [0.2.1](https://github.com/lisniuse/Deckiyo/releases/tag/v0.2.1) — 2026-12-20

- Manage CodeWhale background programs from the title bar. Inspect port hints, open the source chat or confirm stopping the process.
- Restore the last window, sidebar, page and reading position on a normal exit.
- Choose separate interface, conversation and code block fonts and sizes under Appearance.
- Show average output tokens per second beside each reply's input and output totals when duration and usage are available.
- Remember reasoning effort per conversation across switches and restarts. Show how CodeWhale 0.10.5 maps Medium to High on DeepSeek.
- Add native ARM64 packages for Windows and Linux, including architecture-specific automatic updates. The macOS universal package supports Intel and Apple Silicon.
- Configure the output allowance, retry on an empty output-limit response and the shared retry count under Settings → CodeWhale. Restart the service from settings when idle.
- Render long chats, the sidebar, search results and the turn navigator near the viewport. Open a search result at the matching turn.
- Read local history in the background, skip unchanged snapshots on refresh and load reasoning and tool results on demand.
- Keep live reasoning scrolled to the newest text until you scroll up. Return to the bottom to resume.
- Launch the local CodeWhale process in the background and skip redundant profile writes and executable searches during startup.
- Start a chat directly from the context menu of a project or pinned folder.

## [0.2.0](https://github.com/lisniuse/Deckiyo/releases/tag/v0.2.0) — 2026-12-19

### Conversations

- Run multiple CodeWhale conversations in parallel. Keep streaming replies, drafts, tool calls, cancellation and withdrawal scoped to their chat.
- Answer CodeWhale questions in the original turn, including multiple questions, multiple selections, custom responses and skips. Preserve drafts across concurrent chats.
- Interleave visible reasoning, replies and independently collapsible groups of consecutive tool calls in live and restored conversations.
- Fold completed work into an elapsed-time row above the final reply. Restore earlier timings from matching CodeWhale turns when available.
- Show line numbers and theme-aware syntax colors in Markdown code blocks.
- Copy user messages and hover over a completed reply to see its localized date and time. Remove the edit action below completed replies.
- Group session search results by project, show matching excerpts and preview the latest matching exchange with keyboard navigation.

### Workspaces and attachments

- Start a chat outside a project, in a temporary workspace, or in a folder selected by search or browsing. Clean up temporary chats on quit and after an interrupted shutdown.
- Pin chats and folders independently. Collapse Pinned, Projects and Recent separately and browse all unpinned chats by last activity.
- Add folders to Projects by dropping them on the main window. Keep empty projects across restarts.
- Open pinned and project folders in a file manager, terminal or any editor configured under Settings.
- Paste screenshots and files into the composer, pick multiple attachments, and restore attachments with a withdrawn message.
- Drop files and images onto the composer without submitting the draft.
- Open sent attachments from chat bubbles and retain clipboard screenshots with saved chats.

### CodeWhale and scheduled tasks

- Manage skills, MCP servers and scheduled tasks through CodeWhale from the sidebar.
- Manage schedules, skills, MCP servers and providers from chat through per-turn dynamic tools. Review changes locally and enter API keys in a separate masked field.
- Route schedules to a dedicated chat, the current chat or a new chat per run. Open unread results from the sidebar or a notification, review Markdown reports and continue the conversation.
- Reuse the running CodeWhale service across workspaces for schedules and global skills. Preview local project skills separately. Keep scheduled work from temporary chats in persistent folders.
- Browse local skill descriptions and instructions without starting CodeWhale or its scheduler.
- Show searchable skill folder paths and open them from skill cards.
- Place skill origin badges next to skill names in both local and connected views.
- Select supported API protocols per CodeWhale provider.
- Start the local CodeWhale service at launch by default, show failures and provide a retry button and an opt-out.
- Replace the command browser and embedded terminal with desktop controls for configuration diagnostics and session receipts.

### Desktop and updates

- Check for stable PilotDeck releases manually or automatically and optionally install a verified package for the next launch.
- Launch PilotDeck at login for the current user on Windows, macOS and Linux.
- Reopen the existing PilotDeck window on repeat launches, including when minimized to the tray.
- Add separate completion banners and sound preferences for conversations and scheduled tasks.
- Show background-only completion alerts with message previews and links back to the originating chat.
- Show the view from a sailboat helm on the home screen.
- Document Windows startup and memory measurements with a reproducible PowerShell benchmark.

## [0.1.0](https://github.com/lisniuse/Deckiyo/releases/tag/v0.1.0) — 2026-12-19

First public release.

- Resume CodeWhale conversations from a project tree and jump between turns in long chats.
- Read streaming Markdown, expand tool activity, and withdraw a running request for editing.
- Choose a model, reasoning effort, and permissions for the current conversation.
- Manage providers and CodeWhale settings, run commands, and open an interactive terminal.
- Choose from 16 themes and switch between English and Simplified Chinese. New installations start in English.
- Keep tasks running in the system tray and remember how the window should close.
- Check the installed CodeWhale version and find a download when the CLI is missing.
