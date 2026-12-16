# Security policy

## Reporting a vulnerability

Please **do not** open a public issue for security problems. Use GitHub's private vulnerability
reporting on this repository: **Security** tab, then **Report a vulnerability**.

You can expect an acknowledgement within 7 days.

## What matters most for pitcrew

- Anything that exposes or touches a CLI's login or credentials.
- A background worker writing outside its git worktree.
- A worker getting more permission than the configuration allows.
- Secrets ending up in logs or recorded fixtures.
- Anything that lets another computer, or a web page, read the dashboard.

## Supported versions

pitcrew has no release yet. Before 1.0, only the latest minor release will receive fixes.

## Known limits

Acceptance commands run unsandboxed, with your account, and execute code a worker wrote. The
`[verify] allow` list limits which commands start; it does not sandbox them. See
[Vendor terms and safety](docs/src/terms-and-safety.md).
