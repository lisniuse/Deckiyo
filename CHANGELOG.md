# Changelog

## Unreleased

- Fold completed work into an elapsed-time row above the final reply. Restore earlier timings from matching CodeWhale turns when available.

- Interleave visible reasoning, replies and independently collapsible groups of consecutive tool calls in live and restored conversations.
- Show searchable skill folder paths and open them from skill cards.
- Route schedules to a dedicated chat, the current chat or a new chat per run. Open unread results from the sidebar or a notification, review Markdown reports and continue the conversation.

- Reuse the running CodeWhale service across workspaces for schedules and global skills. Preview local project skills separately. Keep scheduled work from temporary chats in persistent folders.
- Show the view from a sailboat helm on the home screen.

- Answer CodeWhale questions in the original turn, including multiple questions, multiple selections, custom responses and skips. Preserve drafts across concurrent chats.
- Manage schedules, skills, MCP servers and providers from chat through per-turn dynamic tools. Review changes locally and enter API keys in a separate masked field.

- Add folders to Projects by dropping them on the main window. Keep empty projects across restarts.
- Open sent attachments from chat bubbles and retain clipboard screenshots with saved chats.
- Show background-only completion alerts with message previews and links back to the originating chat.
- Select supported API protocols per CodeWhale provider.

- Open pinned and project folders in a file manager, terminal or any editor configured under Settings.
- Start the local CodeWhale service at launch by default, show failures and provide a retry button and an opt-out.
- Drop files and images onto the composer without submitting the draft.

- Paste screenshots and files into the composer, pick multiple attachments, and restore attachments with a withdrawn message.
- Copy user messages and hover over a completed reply to see its localized date and time. Remove the edit action below completed replies.
- Place skill origin badges next to skill names in both local and connected views.

- Start a chat outside a project, in a temporary workspace, or in a folder selected by search or browsing. Clean up temporary chats on quit and after an interrupted shutdown.
- Pin chats and folders independently. Collapse Pinned, Projects and Recent separately and browse all unpinned chats by last activity.

- Run multiple CodeWhale conversations in parallel. Keep streaming replies, drafts, tool calls, cancellation and withdrawal scoped to their chat.

- Reopen the existing PilotDeck window on repeat launches, including when minimized to the tray.
- Browse local skill descriptions and instructions without starting CodeWhale or its scheduler.

- Manage skills, MCP servers and scheduled tasks through CodeWhale from the sidebar.
- Show line numbers and theme-aware syntax colors in Markdown code blocks.
- Add separate completion banners and sound preferences for conversations and scheduled tasks.

- Replace the command browser and embedded terminal with desktop controls for configuration diagnostics and session receipts.
- Group session search results by project, show matching excerpts and preview the latest matching exchange with keyboard navigation.
- Check for stable PilotDeck releases manually or automatically and optionally install a verified package for the next launch.
- Launch PilotDeck at login for the current user on Windows, macOS and Linux.
- Document Windows startup and memory measurements with a reproducible PowerShell benchmark.

## [0.1.0](https://github.com/lisniuse/PilotDeck/releases/tag/v0.1.0) — 2026-12-19

First public release.

- Resume CodeWhale conversations from a project tree and jump between turns in long chats.
- Read streaming Markdown, expand tool activity, and withdraw a running request for editing.
- Choose a model, reasoning effort, and permissions for the current conversation.
- Manage providers and CodeWhale settings, run commands, and open an interactive terminal.
- Choose from 16 themes and switch between English and Simplified Chinese. New installations start in English.
- Keep tasks running in the system tray and remember how the window should close.
- Check the installed CodeWhale version and find a download when the CLI is missing.
