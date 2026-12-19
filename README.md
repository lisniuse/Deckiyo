<p align="center">
  <img src="assets/pilot.svg" width="76" alt="PilotDeck logo">
</p>

<h1 align="center">PilotDeck</h1>

<p align="center"><strong>A native desktop client for the CodeWhale coding agent</strong></p>

<p align="center">
  English · <a href="README.zh-CN.md">简体中文</a> ·
  <a href="https://github.com/lisniuse/PilotDeck/releases">Downloads</a> ·
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

Open a project, pick up a CodeWhale session, and see which files the agent reads or changes as it works. PilotDeck brings chats, model settings, and a terminal into one window on Windows, macOS, and Linux.

![PilotDeck in dark mode with workspace history, tool calls, a Markdown table and a code block](docs/screenshots/chat-en.png)

## Get started

1. Download the build for your platform from [PilotDeck releases](https://github.com/lisniuse/PilotDeck/releases) or [build from source](#build-from-source).
2. Install [CodeWhale](https://github.com/codewhale-hq/CodeWhale/releases). PilotDeck looks for the CLI on your `PATH` and in common installation folders. If it cannot find it, open **Settings → CodeWhale** to download the CLI or select its executable. Save the path.
3. Open **Settings → General → Providers & models** to check your provider and model. Changes saved here update CodeWhale's own configuration. If your provider requires sign-in, use **Terminal**.
4. Pick a project folder in the title bar. Start in **Read only** and ask, “Where does this project load its configuration?” Expand the tool calls to inspect the files CodeWhale read.

PilotDeck ships as a single executable for each platform. The CodeWhale CLI runs separately. This release was tested with CodeWhale `0.10.5`. Existing CodeWhale users can keep their configuration and credentials.

![Light theme with recent chats grouped by project and the model selector beside Send](docs/screenshots/home-en.png)

## Working with an agent

| Task | How to do it |
| --- | --- |
| Resume a conversation | Expand a project under **Recent chats**. Select a session to reopen its workspace and continue with its session ID. |
| Review a long answer | Follow the streaming Markdown, expand tool calls or available reasoning, and use the marks beside the chat to jump between turns. |
| Change models | Click the model beside Send. Choose a model and adjust reasoning effort. The ∞ button selects CodeWhale's **Auto** mode. |
| Correct a running request | Click the pencil below your message to stop the task and return the prompt to the editor. Existing draft text stays below it. |
| Run a CLI command | Browse **Commands** for a generated form or use **Terminal** for slash commands, approvals, and interactive workflows. |
| Keep working in the background | Close the window and choose **Minimize to tray**. Change a remembered choice under **Settings → General**. |

Press **Enter** to send and **Shift + Enter** for a new line. Use **Ctrl + N** for a new chat, **Ctrl + K** to search, **Ctrl + O** to open a folder, and **Ctrl + ,** for settings. On macOS use **Command** in place of Ctrl.

## Make it yours

Choose a light and a dark theme from 16 built-in palettes. Switch between them in the title bar. English is the default for new installations. Switch to Simplified Chinese in **Settings → General → Language**.

| General settings | Appearance |
| --- | --- |
| ![General settings with language, permissions, providers and close behavior](docs/screenshots/settings-en.png) | ![Eight light and eight dark theme previews](docs/screenshots/themes-en.png) |

## Permissions and local data

New installations start in **Read only**. Set a default under **Settings → General** or change it for the current chat in the composer. The embedded terminal follows CodeWhale's own permission settings.

> [!WARNING]
> **Full access (YOLO)** skips approvals and disables the CodeWhale sandbox. It can run commands and change files outside the workspace with your account privileges. Setting it as the default applies it to new and resumed chats across all projects.

- PilotDeck stores preferences, plaintext chat history, and local titles under `~/.pilot-deck/`. Keep this directory private. Files read by tools may be sent to your configured model provider.
- Renaming and removing recent chats affects PilotDeck's local view. Removing a folder from this list leaves its files and the original CodeWhale sessions intact.
- Withdrawing a message stops the current task. It cannot undo completed actions or erase content already saved or sent by CodeWhale.

## Build from source

Install stable Rust with Cargo and Git. Windows builds require MSVC and the Windows SDK. On macOS install Xcode Command Line Tools. Linux needs a desktop session with X11 or Wayland and system fonts. Tray support depends on a StatusNotifier host.

```sh
git clone https://github.com/lisniuse/PilotDeck.git
cd PilotDeck
cargo build --release --locked
```

Run `target/release/pilotdeck.exe` on Windows or `target/release/pilotdeck` on macOS and Linux. You can pass a workspace directory as the first argument.

See [Contributing](CONTRIBUTING.md) for tests, [Security](SECURITY.md) for private reporting, and the [changelog](CHANGELOG.md) for release notes.

## License and credits

PilotDeck is an independent project licensed under [GPL-3.0-or-later](LICENSE). It uses [CPUI](https://github.com/DEEIX-AI/cpui) for native rendering and adapts the built-in palettes from [Winc](https://github.com/DEEIX-AI/Winc). See [NOTICE](NOTICE) and the [third-party licenses](licenses/). [CodeWhale](https://github.com/codewhale-hq/CodeWhale) is maintained and distributed separately.
