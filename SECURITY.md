# Security policy

Report security issues privately through [GitHub's vulnerability reporting form](https://github.com/lisniuse/PilotDeck/security/advisories/new). Please avoid posting sensitive details in public issues or pull requests.

Include the PilotDeck and CodeWhale versions, operating system, permission mode, and the smallest reproduction you can share safely. Use a disposable workspace and dummy credentials. Do not attach your full settings, chat history, or engine state.

## Trust boundaries

- PilotDeck launches the CodeWhale executable you configure. Obtain the CLI from its official releases and check the path in Settings.
- CodeWhale may send selected project content to your provider. Check the provider URL before saving or entering credentials.
- Full access skips approvals and disables sandboxing. Only enable it in workspaces you trust. The embedded terminal follows CodeWhale's own policy.
- Chat history under `~/.pilot-deck/` is plaintext. Tool output and screenshots may contain sensitive content even when common secret fields are masked.

If you have already published a credential, revoke it at the provider before sharing any further details.
