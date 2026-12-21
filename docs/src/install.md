# Install

> **Status:** there is no release yet. Antigravity works as a worker; Codex and Claude workers are
> not built. Building from source is only useful if you want to try it or help develop it.

You need git and a Rust toolchain.

```console
$ git clone https://github.com/divy042000/pitcrew.git
$ cargo install --path pitcrew/crates/pitcrew
```

## After the first release

Once a release exists at <https://github.com/divy042000/pitcrew/releases>, these one-line installers will work. Until then, building from source with `cargo` above is the way in.

Every installer downloads the prebuilt binary from the GitHub release; pitcrew never needs Rust after that.

- **macOS and Linux:**

  ```console
  $ curl --proto '=https' --tlsv1.2 -LsSf https://github.com/divy042000/pitcrew/releases/latest/download/pitcrew-installer.sh | sh
  ```

- **Windows PowerShell:**

  ```powershell
  powershell -ExecutionPolicy Bypass -c "irm https://github.com/divy042000/pitcrew/releases/latest/download/pitcrew-installer.ps1 | iex"
  ```

- **npm** (scoped `@divy042000/pitcrew` because the plain npm name `pitcrew` belongs to another project):

  ```console
  $ npm install -g @divy042000/pitcrew
  $ npx @divy042000/pitcrew init
  ```

- **Release archives** (`pitcrew-<target>.tar.xz`, or `pitcrew-x86_64-pc-windows-msvc.zip` on Windows) for `aarch64-apple-darwin`, `x86_64-apple-darwin`, `aarch64-unknown-linux-gnu`, and `x86_64-unknown-linux-gnu`, alongside `pitcrew-installer.sh`, `pitcrew-installer.ps1`, and `pitcrew-npm-package.tar.gz`.

Releases are built by a workflow that runs only when the maintainer pushes a version tag, so nothing
is published by accident.
