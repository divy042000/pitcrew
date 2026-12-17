//! A cheap outline of the repository: its tracked files and the names they
//! define. It reads line starts only, with no parser, so it is fast and rough.

use std::fs;
use std::io;
use std::path::Path;
use std::process::Command;

use serde::Serialize;

/// Files bigger than this are left out; they are rarely source.
const MAX_FILE: u64 = 200 * 1024;

/// A file and the names it defines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileOutline {
    /// Path from the repository root, with `/` separators.
    pub path: String,
    /// Names of functions, types and so on, in file order.
    pub symbols: Vec<String>,
}

/// Outlines the files `git ls-files` lists under `root`, leaving out files over
/// 200 KB and files that aren't UTF-8 text.
pub fn outline(root: &Path) -> io::Result<Vec<FileOutline>> {
    let listed = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["ls-files", "-z"])
        .output()?;
    if !listed.status.success() {
        return Err(io::Error::other(format!(
            "git ls-files failed: {}",
            String::from_utf8_lossy(&listed.stderr).trim()
        )));
    }
    let mut files = Vec::new();
    for path in String::from_utf8_lossy(&listed.stdout)
        .split('\0')
        .filter(|p| !p.is_empty())
    {
        let full = root.join(path);
        let Ok(meta) = fs::metadata(&full) else {
            continue;
        };
        if !meta.is_file() || meta.len() > MAX_FILE {
            continue;
        }
        let Ok(text) = fs::read_to_string(&full) else {
            continue;
        };
        files.push(FileOutline {
            path: path.to_string(),
            symbols: symbols(path, &text),
        });
    }
    Ok(files)
}

/// The identifier at the start of `text`.
fn name(text: &str) -> Option<String> {
    let end = text
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$'))
        .unwrap_or(text.len());
    (end > 0).then(|| text.get(..end).unwrap_or_default().to_string())
}

/// The name after the first of `prefixes` that `line` starts with.
fn after(line: &str, prefixes: &[&str]) -> Option<String> {
    prefixes
        .iter()
        .find_map(|prefix| line.strip_prefix(prefix).and_then(name))
}

/// Strips visibility and qualifiers such as `pub(crate) async` from a Rust line.
fn rust_item(line: &str) -> &str {
    let mut rest = line;
    loop {
        let next = [
            "pub(crate) ",
            "pub(super) ",
            "pub ",
            "async ",
            "const ",
            "unsafe ",
        ]
        .iter()
        .find_map(|q| rest.strip_prefix(q));
        match next {
            Some(r) => rest = r,
            None => return rest,
        }
    }
}

/// The names a file defines, judged by its extension. Unknown extensions give
/// none.
#[must_use]
pub fn symbols(path: &str, text: &str) -> Vec<String> {
    let extension = path.rsplit_once('.').map_or("", |(_, e)| e);
    text.lines()
        .map(str::trim)
        .filter_map(|line| match extension {
            "rs" => after(
                rust_item(line),
                &["fn ", "struct ", "enum ", "trait ", "impl "],
            ),
            "py" => after(line, &["def ", "class ", "async def "]),
            "ts" | "tsx" | "js" => after(
                line,
                &[
                    "export default function ",
                    "export async function ",
                    "export function ",
                    "async function ",
                    "function ",
                    "export class ",
                    "class ",
                    "export const ",
                ],
            ),
            "go" => line
                .strip_prefix("func ")
                .and_then(|rest| {
                    // A method names its receiver first: `func (s *Server) Handle(`.
                    let rest = match rest.strip_prefix('(') {
                        Some(inner) => inner.split_once(')')?.1.trim_start(),
                        None => rest,
                    };
                    name(rest)
                })
                .or_else(|| after(line, &["type "])),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rust_names() {
        let text = "pub fn list_orders() {}\n    fn helper() {}\npub(crate) async fn go() {}\n\
                    pub struct Order;\nenum Kind {}\npub trait Store {}\nimpl Order {}\n\
                    impl<T> Wrapper<T> {}\nlet fn_like = 1;\n// fn commented()";
        assert_eq!(
            symbols("src/lib.rs", text),
            [
                "list_orders",
                "helper",
                "go",
                "Order",
                "Kind",
                "Store",
                "Order"
            ]
        );
    }

    #[test]
    fn python_names() {
        let text =
            "def run():\n    pass\nclass Orders:\n    async def fetch(self):\n        pass\n";
        assert_eq!(symbols("a.py", text), ["run", "Orders", "fetch"]);
    }

    #[test]
    fn typescript_and_javascript_names() {
        let text = "export function list() {}\nfunction local() {}\nexport class Api {}\n\
                    class Hidden {}\nexport const handler = () => {};\nexport async function go() {}\n";
        assert_eq!(
            symbols("a.ts", text),
            ["list", "local", "Api", "Hidden", "handler", "go"]
        );
        assert_eq!(symbols("a.js", "function a() {}"), ["a"]);
        assert_eq!(symbols("a.tsx", "export class B {}"), ["B"]);
    }

    #[test]
    fn go_names() {
        let text = "func Main() {}\nfunc (s *Server) Handle(w int) {}\ntype Order struct {}\n";
        assert_eq!(symbols("a.go", text), ["Main", "Handle", "Order"]);
    }

    #[test]
    fn unknown_files_have_no_symbols() {
        assert_eq!(symbols("README.md", "fn nope()").len(), 0);
        assert_eq!(symbols("Makefile", "def x").len(), 0);
    }

    #[test]
    fn a_repository_is_outlined_from_its_tracked_files() {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            assert!(
                Command::new("git")
                    .arg("-C")
                    .arg(dir.path())
                    .args(args)
                    .status()
                    .unwrap()
                    .success()
            );
        };
        git(&["init", "-q"]);
        fs::create_dir_all(dir.path().join("src")).unwrap();
        fs::write(dir.path().join("src/lib.rs"), "pub fn one() {}\n").unwrap();
        fs::write(dir.path().join("notes.txt"), "hello\n").unwrap();
        fs::write(
            dir.path().join("big.rs"),
            "pub fn big() {}\n".repeat(20_000),
        )
        .unwrap();
        fs::write(dir.path().join("binary.rs"), [0xff_u8, 0xfe, 0x00]).unwrap();
        fs::write(dir.path().join("untracked.rs"), "pub fn no() {}\n").unwrap();
        git(&["add", "src", "notes.txt", "big.rs", "binary.rs"]);
        let files = outline(dir.path()).unwrap();
        let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["notes.txt", "src/lib.rs"]);
        assert_eq!(files[1].symbols, ["one"]);
    }
}
