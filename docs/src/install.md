# Install

> **Status:** there is no release yet, and pitcrew can't run a real worker CLI yet. Building from
> source is only useful if you want to help develop it.

You need git and a Rust toolchain.

```console
$ git clone https://github.com/divy042000/pitcrew.git
$ cargo install --path pitcrew/crates/pitcrew
```

## After the first release

Once a release exists, this will work. It doesn't yet.

- Download the binary for your Windows, macOS or Linux system from the project's GitHub Releases page.

Releases are built by a workflow that runs only when the maintainer pushes a version tag, so nothing
is published by accident.
