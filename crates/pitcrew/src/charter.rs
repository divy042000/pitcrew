//! The charter: what the founder has approved, so that autonomy can't be widened
//! by anyone else. Any edit to `pitcrew.toml` or `charter.md` cancels the approval.

use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::Path;

use sha2::{Digest as _, Sha256};

/// Where the approval is kept, inside the project.
pub const APPROVAL_FILE: &str = ".pitcrew/charter.approved";

/// The founder's own notes on what agents may and may not do.
const CHARTER_DOC: &str = ".pitcrew/brain/charter.md";

fn read_or_empty(path: &Path) -> io::Result<Vec<u8>> {
    match fs::read(path) {
        Ok(bytes) => Ok(bytes),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

/// A fingerprint of the exact bytes of `pitcrew.toml` and the charter document.
pub fn digest(root: &Path) -> io::Result<String> {
    let mut hash = Sha256::new();
    hash.update(read_or_empty(&root.join(crate::commands::CONFIG_FILE))?);
    hash.update(b"\n--\n");
    hash.update(read_or_empty(&root.join(CHARTER_DOC))?);
    Ok(hash.finalize().iter().fold(String::new(), |mut out, byte| {
        // Writing to a String can't fail.
        let _ = write!(out, "{byte:02x}");
        out
    }))
}

/// Whether the founder has approved the charter as it is now.
pub fn approved(root: &Path) -> io::Result<bool> {
    let saved = read_or_empty(&root.join(APPROVAL_FILE))?;
    Ok(!saved.is_empty() && String::from_utf8_lossy(&saved).trim() == digest(root)?)
}

/// Records the charter as it is now as approved.
pub fn approve(root: &Path) -> io::Result<()> {
    let path = root.join(APPROVAL_FILE);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(path, format!("{}\n", digest(root)?))
}
