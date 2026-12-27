# Deckiyo contributor instructions

## Scope

These instructions apply to the entire repository. Deckiyo is a native Rust and CPUI desktop client for CLI agents and custom ACP connections. Keep each backend's behavior, permissions and settings distinct from Deckiyo preferences.

## Commits

Use [Conventional Commits 1.0.0](https://www.conventionalcommits.org/en/v1.0.0/) for every new commit. Write a concise subject in the form `type(scope): description`. The scope is optional. Use `!` immediately before the colon for a breaking change, or include a `BREAKING CHANGE:` footer. Leave a blank line before a body or footer.

Allowed types are `feat`, `fix`, `docs`, `style`, `refactor`, `perf`, `test`, `build`, `ci`, `chore` and `revert`. Use a meaningful scope such as `updates`, `settings`, `tray`, `chat` or `i18n`. Keep each commit focused. Examples include `feat(settings): support launch at login` and `fix(updates): reject incomplete downloads`.

Enable the versioned hook with `git config --local core.hooksPath .githooks`. Check the subject before committing. Preserve existing history and the user's unrelated work.

## Implementation

- Use PowerShell 7 on Windows. Respect local command wrappers where configured.
- Support Windows, macOS and Linux. Keep resources embedded and retain the single executable per platform.
- Keep CodeWhale execution behind task-specific desktop controls. Do not add a command launcher or an interactive terminal.
- Keep new installations in English. Add interface strings to both `locales/en.json` and `locales/zh-CN.json`.
- Store application preferences under `~/.pilot-deck/`. Use the OS login mechanism only when enabled by the user.
- Use synthetic data in tests and screenshots. Never commit credentials, user settings, conversation files or machine-specific paths.
- Keep dependencies locked. Review third-party notices and both READMEs when behavior or dependencies change.

## Verification

Run `cargo fmt --all -- --check`, `cargo clippy --release --locked --all-targets -- -D warnings` and `cargo test --release --locked` before publishing. Test platform-specific behavior on its target. Run integration tests only with isolated credentials, temporary directories and the appropriate local fixture. Never install test updates over a developer's working executable or change actual login settings during tests.
