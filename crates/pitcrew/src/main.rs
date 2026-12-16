//! The `pitcrew` command-line program. It has no commands yet.

use std::io::Write as _;

fn main() -> std::io::Result<()> {
    writeln!(
        std::io::stdout(),
        "pitcrew {} (early development, no commands yet)",
        env!("CARGO_PKG_VERSION")
    )
}
