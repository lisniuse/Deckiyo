# Muse Code and CLI updates

[简体中文](agent-updates.zh-CN.md) · [Deckiyo](../README.md)

## Connect Muse Code

1. Install [Muse Code](https://dev.meta.ai/docs/muse-code) and sign in through Muse. Deckiyo requires version 1.4.25 or later for ACP. Select a trusted workspace.
2. Open **Settings → Agent backends → Muse Code → Executable and connection**. Leave the path blank for automatic detection or select the installed program. Windows users can select the official `muse.cmd` launcher. Deckiyo reads its active version and runs the versioned executable directly.
3. In **Providers & models**, use **Test ACP connection** to check the protocol handshake. **Load models** queries the CLI from a temporary folder with session logging disabled. Neither action sends a prompt. **Test model → Run test** sends a short prompt and may incur charges.
4. Choose a model and reasoning effort in the composer. The available options come from the session. Muse manages sign-in, accounts and providers.

**Ask as needed** lets Muse run actions allowed by its rules. Other actions can prompt you for approval. This mode permits changes and does not provide a read-only sandbox. **Full access** requests unrestricted access from Muse. Deckiyo checks the effective permission setting before sending the prompt. Scheduled runs use **Ask as needed** and stop when a question or approval request requires a person.

Enable **Show native CLI history in the sidebar** to import local conversations. Deckiyo reads the visible committed events under `$XDG_DATA_HOME/muse/sessions`, normally `~/.local/share/muse/sessions`. Without this directory, it tries the ACP session list. Continuing a saved conversation requires Muse to load its original session ID. Temporary chats disable Muse session logging and pass previous text from memory. **Compact context** runs on saved chats. Deckiyo requires a completion event before reporting success.

## Choose an update policy

Open **Settings → Agent backends** and select the CLI. Under **Executable and connection**, save any path changes and choose **Check for updates**. Deckiyo shows the current and stable versions when available. Claude Code may also show a separate latest version.

- **Check this CLI daily** checks on startup and every 24 hours while Deckiyo runs, including in the tray. This setting only checks for releases.
- **Update CLI** requests the specific version shown after a one-time confirmation. **Install updates when idle** requires separate approval for that CLI, path, installation source and major version. Only verified installations that accept an exact target qualify.
- **Run the vendor updater** requires confirmation for each update. The vendor can select a different release, including a new major version, after you confirm. A previous automatic approval cannot authorize this action.

Both automatic options start off. Each backend has its own preferences.

| Installation | Update method |
| --- | --- |
| Global npm installations of Codex CLI, Claude Code, OpenCode or Pi | Deckiyo verifies the Node installation, package name and installed version. It uses npm from that installation to request the exact stable version. The package may run installation scripts. |
| Native OpenCode in `~/.opencode/bin` | Deckiyo passes the exact version to `upgrade` and checks that the program advertises a target argument before running the updater. |
| Recognized native Antigravity CLI, Codex CLI or Claude Code | Confirm each use of the built-in updater. |
| Official stable Muse launcher | Confirm each update. The local launcher must match the copy published by Meta. It runs in install-only mode with interactive sign-in disabled. Windows requires PowerShell 7. |
| CodeWhale | Check only. Use the original distribution to protect patched builds, companion binaries and running services. |
| Jcode | Check only. Update through Jcode so you control its stable, preview or source channel and shared launcher. |
| Homebrew, OS packages, app bundles or unrecognized locations | Update through the original package manager or follow the official installation guide. |
| Custom ACP | Only a manual local version check is available. |

Close copies launched outside Deckiyo before updating. A queued update waits for active Deckiyo work on that CLI and can be cancelled. During installation Deckiyo blocks new tasks on that backend. Automatic updates stay within the current major series. If the reported version differs from the expected release, verify the path and version before trying again. A failed verification does not undo an update the vendor has already installed.

Deckiyo requests `CODEWHALE_UPDATE_MODE=off` for the CodeWhale child processes it starts. This prevents compatible versions from applying a staged update at startup unless an organization policy takes precedence. It leaves standalone CLI launches and global settings unchanged. Jcode starts with `--no-update`.

These preferences live in `~/.pilot-deck/config.json`. The desktop updater under **About** is separate.
