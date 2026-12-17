//! Changing `pitcrew.toml` without losing the comments in it.

use std::collections::BTreeMap;

use pitcrew_core::Config;
use pitcrew_core::org::Role;
use serde::Serialize;
use toml_edit::DocumentMut;

/// `text` with its `[org]` table replaced by `org`. Everything else, comments
/// included, stays as it was. The result is checked as pitcrew will load it; if
/// it isn't valid, the reason comes back and nothing should be written.
pub fn replace_org(text: &str, org: &BTreeMap<String, Role>) -> Result<String, String> {
    #[derive(Serialize)]
    struct Wrap<'a> {
        org: &'a BTreeMap<String, Role>,
    }
    let mut doc: DocumentMut = text
        .parse()
        .map_err(|e| format!("pitcrew.toml can't be read: {e}"))?;
    if org.is_empty() {
        doc.remove("org");
    } else {
        let fresh: DocumentMut = toml::to_string(&Wrap { org })
            .map_err(|e| e.to_string())?
            .parse()
            .map_err(|e| format!("{e}"))?;
        let table = fresh
            .get("org")
            .cloned()
            .ok_or_else(|| "the organisation is empty".to_string())?;
        doc.insert("org", table);
    }
    let edited = doc.to_string();
    Config::from_toml(&edited).map_err(|e| e.to_string())?;
    Ok(edited)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pitcrew_core::org::RoleKind;

    fn role(kind: RoleKind, staff: &[&str]) -> Role {
        Role {
            kind,
            staff: staff.iter().map(ToString::to_string).collect(),
            reports_to: "founder".into(),
            escalate_to: None,
        }
    }

    const BEFORE: &str = "# my project\nhub = \"claude\"  # the one I talk to\n\n[verify]\nallow = []\n\n[org.svp]\nkind = \"principal\"\nstaff = [\"claude:opus\"]\n\n[org.lead]\nkind = \"lead\"\nstaff = [\"codex:mid\"]\n\n[org.sde]\nkind = \"engineer\"\nstaff = [\"codex:old\"]\nreports_to = \"lead\"\n";

    #[test]
    fn the_org_changes_and_comments_elsewhere_stay() {
        let org: BTreeMap<_, _> = [
            (
                "svp".to_string(),
                role(RoleKind::Principal, &["claude:opus"]),
            ),
            ("lead".to_string(), role(RoleKind::Lead, &["codex:mid"])),
            ("sde".to_string(), role(RoleKind::Engineer, &["codex:new"])),
        ]
        .into();
        let edited = replace_org(BEFORE, &org).unwrap();
        assert!(edited.contains("# my project"), "{edited}");
        assert!(edited.contains("# the one I talk to"), "{edited}");
        assert!(
            edited.contains("codex:new") && !edited.contains("codex:old"),
            "{edited}"
        );
    }

    #[test]
    fn an_invalid_org_is_refused_with_the_reason() {
        let org: BTreeMap<_, _> =
            [("sde".to_string(), role(RoleKind::Engineer, &["codex:new"]))].into();
        let error = replace_org(BEFORE, &org).unwrap_err();
        assert!(error.contains("principal"), "{error}");
        let org: BTreeMap<_, _> = [
            (
                "svp".to_string(),
                role(RoleKind::Principal, &["claude:opus"]),
            ),
            ("lead".to_string(), role(RoleKind::Lead, &["codex:mid"])),
            ("sde".to_string(), role(RoleKind::Engineer, &["nonsense"])),
        ]
        .into();
        assert!(replace_org(BEFORE, &org).is_err());
    }
}
