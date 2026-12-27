# Contributing to Deckiyo

Issues and pull requests in English or Simplified Chinese are welcome. Deckiyo is a desktop client for CLI agents. If a change depends on a particular CLI version, specify the version and the command or event it exposes.

## Local development

Install Git and stable Rust, then follow the [platform notes](README.md#build-from-source). Run `cargo run --locked` to launch the application. The app uses the current directory as its initial workspace.

```sh
cargo fmt --all -- --check
cargo clippy --release --locked --all-targets -- -D warnings
cargo test --release --locked
```

The default test suite uses synthetic sessions and offscreen CPUI windows. Most ignored tests need a specific local CLI, a disposable profile and a loopback provider. Use the [fixture scripts](scripts) for those tests. Run only the test you have configured. Keep tests away from personal credentials and live workspaces. The PR tests use a mock transport. The CLI maintenance fixture uses a temporary executable and a simulated updater.

Run the isolated update and rendering checks separately with the following commands.

```sh
cargo test --release --locked agents::maintenance::tests::isolated_cli_lifecycle -- --ignored --exact
cargo test --release --locked tests::long_chat_performance -- --ignored --exact --nocapture
```

For CodeWhale, pass the absolute path to a trusted CLI to `python scripts/test-workspace.py`. It creates disposable profiles and exercises the settings pages, provider edits, skills, task management, chat history and cancellation. Use `scripts/test-models.py` for local model probes and `scripts/test-parallel.py` for parallel turns. The stubs bind to loopback. The workspace fixture selects CodeWhale's file-backed credential store and uses only dummy keys. Windows may retain protected plugin files in temporary test folders.

## Refresh README screenshots

On Windows, install Pillow for Python 3. Set `PILOTDECK_PREVIEWS` to an empty directory outside the repository for both commands.

```powershell
cargo test --release --locked
python scripts/readme-screenshots.py
```

Review the English and Chinese PNGs in `docs/screenshots/` for clipped text and local paths. Keep the raw test renders out of Git. Unset `PILOTDECK_PREVIEWS` after exporting.

## Where to make changes

| Area | Files |
| --- | --- |
| Desktop layout and window lifecycle | `src/main.rs`, `src/chrome.rs`, `src/tray.rs` |
| Conversations and Markdown | `src/conversation.rs`, `src/markdown_view.rs`, `src/activity.rs` |
| Split conversations, search and handoffs | `src/panes.rs`, `src/find.rs`, `src/studio/relay/` |
| CLI requests and history | `src/engine.rs`, `src/agents/`, `src/state.rs`, `src/history.rs` |
| CLI update sources and policies | `src/agents/maintenance.rs`, `src/agents/maintenance/` |
| Checkpoints, reviews and Git worktrees | `src/rewind/`, `src/studio/review/`, `src/studio/team.rs` |
| Settings and providers | `src/preferences.rs`, `src/routes.rs`, `src/hub/` |
| Login and desktop updates | `src/startup.rs`, `src/app_update.rs` |
| Interface text | `locales/en.json` and `locales/zh-CN.json` |

Keep UI text in both language catalogs. Preserve the distinction between Deckiyo preferences and changes to the shared CodeWhale configuration.

## Commit messages

Use [Conventional Commits](https://www.conventionalcommits.org/en/v1.0.0/). For example, `feat(settings): support launch at login`. Follow [AGENTS.md](AGENTS.md) for the allowed types and scopes. Enable the Python 3 commit hook with `git config --local core.hooksPath .githooks`. CI checks new non-merge commits on pushes to main and pull requests.

## Pull requests

Branch from `main` and keep unrelated changes separate. Describe what changed and how you tested it. For UI changes, include a screenshot with synthetic data and check both light and dark themes. For dependency updates, commit `Cargo.lock` and review the third-party notices.

Remove credentials, provider endpoints, private code, and local paths from public reports. Follow the [security policy](SECURITY.md) for sensitive findings. Contributions are distributed under the project's [GPL-3.0-or-later license](LICENSE).
