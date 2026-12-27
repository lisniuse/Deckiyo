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

- **Update CLI** asks you to confirm a single update for a supported installation.
- **Check this CLI daily** checks at startup and every 24 hours while Deckiyo runs, including time in the tray.
- **Install updates when idle** becomes available after Deckiyo verifies a supported installation and checks its version. Confirm the program location before enabling it. Each CLI has separate settings. Both automatic options start off.

| Installation | Update method |
| --- | --- |
| Global npm packages for Codex CLI, Claude Code, OpenCode or Pi | Deckiyo verifies the Node prefix, package name and version, then invokes npm from that prefix for the selected stable version. The package may run installation scripts. |
| Recognized native installations of Antigravity CLI, Codex CLI, Claude Code or OpenCode | Deckiyo checks that the CLI advertises its own updater before using it. The vendor controls the final build. |
| Official stable Muse launcher | The local launcher must match the copy published by Meta. It runs in install-only mode with interactive sign-in disabled. Windows requires PowerShell 7. |
| CodeWhale or Jcode | Use the original distribution to preserve local CodeWhale builds, running services and Jcode update channels. |
| Homebrew, OS packages, app bundles or unrecognized locations | Follow the installation guide or update through the original package manager. |
| Custom ACP | Only a manual local version check is available. |

Close copies launched outside Deckiyo before updating. Deckiyo waits for its own active CLI work to finish and blocks new launches of that backend during installation. You can cancel a queued update before installation starts. Deckiyo verifies the installed version after the updater returns. Recheck the executable path if verification fails. Major upgrades require manual review.

These preferences live in `~/.pilot-deck/config.json`. The desktop updater under **About** is separate. Deckiyo leaves each vendor's global CLI update settings unchanged.
