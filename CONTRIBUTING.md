# Contributing to pitcrew

Thanks for your interest. pitcrew is early, so ideas, use cases, bug reports, docs fixes and
support for more AI coding CLIs are all welcome.

## Before you start

For anything larger than a small fix, open an issue first so we can agree on the approach.

## Development setup

You need a stable Rust toolchain. The minimum version is `rust-version` in `Cargo.toml`.

```console
$ cargo build --workspace
$ cargo test --workspace
```

Tests must never need a signed-in AI CLI or the network. CLI behaviour is tested against
recorded output in `tests/fixtures/`, or with the fake runner.

## Before opening a pull request

CI runs these on Windows, Linux and macOS:

```console
$ cargo fmt --all -- --check
$ cargo clippy --workspace --all-targets --all-features -- -D warnings
$ cargo test --workspace --all-features
$ cargo doc --workspace --no-deps
$ cargo deny check
```

Please also:

- Add tests for new behaviour.
- Document every public item.
- Add a line under `## [Unreleased]` in `CHANGELOG.md` for user-visible changes, and update the
  docs in `docs/`.
- Use [Conventional Commits](https://www.conventionalcommits.org/), for example
  `feat(core): add task card type`.

## Recording CLI output

Fixtures must be scrubbed before they are committed: no usernames, home-folder paths, account
emails, session tokens or API keys.

## Ground rules for changes

A change will not be accepted if it:

- reads, copies, stores or forwards any CLI's login or credentials;
- shares one person's subscription with others, or hosts it as a service;
- uses an undocumented or reverse-engineered interface;
- sends telemetry anywhere.

## Licence

By contributing, you agree that your contributions are dual licensed under MIT OR Apache-2.0.
