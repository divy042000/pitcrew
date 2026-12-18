//! The organisation: roles the user names, and which CLI and model staff each.

use std::collections::{BTreeMap, BTreeSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Levels allowed below the founder.
const MAX_LEVELS: usize = 4;

/// Who a role reports to at the top.
pub const FOUNDER: &str = "founder";

/// What a role does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum RoleKind {
    /// Talks to the founder; writes the product and architecture documents.
    Principal,
    /// Writes epics.
    Manager,
    /// Writes cards; may approve.
    Lead,
    /// Writes code.
    Engineer,
    /// Writes tests first and verifies after.
    Qa,
    /// Approves changes.
    Reviewer,
}

/// One role.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Role {
    /// What it does.
    pub kind: RoleKind,
    /// `"cli:model"` choices, most preferred first.
    pub staff: Vec<String>,
    /// The role above, or `"founder"`.
    #[serde(default = "founder")]
    pub reports_to: String,
    /// Where an engineer's card goes after it fails here.
    #[serde(default)]
    pub escalate_to: Option<String>,
}

fn founder() -> String {
    FOUNDER.into()
}

/// The CLI and model of a `"cli:model"` entry.
#[must_use]
pub fn split_staff(entry: &str) -> Option<(&str, &str)> {
    let (cli, model) = entry.split_once(':')?;
    (!cli.is_empty() && !model.is_empty()).then_some((cli, model))
}

/// The staff entries whose CLI can take work now, most preferred first.
#[must_use]
pub fn available_staff(role: &Role, available: impl Fn(&str) -> bool) -> Vec<(&str, &str)> {
    role.staff
        .iter()
        .filter_map(|entry| split_staff(entry))
        .filter(|(cli, _)| available(cli))
        .collect()
}

/// The first staff entry whose CLI can take work now.
#[must_use]
pub fn assign(role: &Role, available: impl Fn(&str) -> bool) -> Option<(&str, &str)> {
    available_staff(role, available).into_iter().next()
}

/// The bottom rung of each engineer ladder: engineers that escalate upwards and
/// that no other role escalates to. Cards start here, so they must be spelled
/// out for the smallest models.
#[must_use]
pub fn entry_levels(roles: &BTreeMap<String, Role>) -> Vec<&str> {
    let escalated_to: BTreeSet<&str> = roles
        .values()
        .filter_map(|r| r.escalate_to.as_deref())
        .collect();
    roles
        .iter()
        .filter(|(name, r)| {
            r.kind == RoleKind::Engineer
                && r.escalate_to.is_some()
                && !escalated_to.contains(name.as_str())
        })
        .map(|(name, _)| name.as_str())
        .collect()
}

/// Follows one link from role to role, returning the names passed through, or
/// an error naming the problem.
fn chain<'a>(
    roles: &'a BTreeMap<String, Role>,
    start: &'a str,
    next: impl Fn(&'a Role) -> Option<&'a str>,
) -> Result<Vec<&'a str>, String> {
    let mut seen = vec![start];
    let mut name = start;
    while let Some(up) = roles.get(name).and_then(&next).filter(|u| *u != FOUNDER) {
        if !roles.contains_key(up) {
            return Err(format!("org.{name} points to unknown role `{up}`"));
        }
        if seen.contains(&up) {
            return Err(format!("org.{start} is part of a loop through `{up}`"));
        }
        seen.push(up);
        name = up;
    }
    Ok(seen)
}

/// Checks an organisation. `known` says whether a CLI exists and `workers`
/// whether it may work below principal level; `vendor` names the company behind a
/// CLI, so two accounts of one vendor are not taken for independent checks.
/// Returns warnings.
pub fn check(
    roles: &BTreeMap<String, Role>,
    known: impl Fn(&str) -> bool,
    workers: impl Fn(&str) -> bool,
    vendor: impl Fn(&str) -> String,
) -> Result<Vec<String>, String> {
    if roles.is_empty() {
        return Ok(Vec::new());
    }
    let mut vendors: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for (name, role) in roles {
        if role.staff.is_empty() {
            return Err(format!("org.{name} has no staff"));
        }
        for entry in &role.staff {
            let Some((cli, _)) = split_staff(entry) else {
                return Err(format!(
                    "org.{name}: write staff as \"cli:model\", not `{entry}`"
                ));
            };
            if !known(cli) {
                return Err(format!("org.{name} names unknown CLI `{cli}`"));
            }
            if role.kind != RoleKind::Principal && !workers(cli) {
                return Err(format!(
                    "org.{name} uses `{cli}` as a worker; turn it on in [runners.{cli}]"
                ));
            }
            vendors.entry(name).or_default().insert(vendor(cli));
        }
        if chain(roles, name, |r| Some(r.reports_to.as_str()))?.len() > MAX_LEVELS {
            return Err(format!(
                "org.{name} is more than {MAX_LEVELS} levels below the founder"
            ));
        }
        if role.escalate_to.is_some() && role.kind != RoleKind::Engineer {
            return Err(format!("org.{name}: only engineers can set escalate_to"));
        }
        let path = chain(roles, name, |r| r.escalate_to.as_deref())?;
        for next in path.into_iter().skip(1) {
            if roles
                .get(next)
                .is_some_and(|r| r.kind != RoleKind::Engineer)
            {
                return Err(format!("org.{name} escalates to `{next}`, not an engineer"));
            }
        }
    }
    for kind in [RoleKind::Principal, RoleKind::Lead, RoleKind::Engineer] {
        if !roles.values().any(|r| r.kind == kind) {
            return Err(format!("org needs at least one {kind:?} role").to_lowercase());
        }
    }
    let engineering: BTreeSet<String> = roles
        .iter()
        .filter(|(_, r)| r.kind == RoleKind::Engineer)
        .filter_map(|(name, _)| vendors.get(name.as_str()))
        .flatten()
        .cloned()
        .collect();
    let warnings = roles
        .iter()
        .filter(|(_, r)| matches!(r.kind, RoleKind::Lead | RoleKind::Reviewer))
        .filter(|(name, _)| {
            vendors
                .get(name.as_str())
                .is_some_and(|own| own.is_subset(&engineering) && engineering.len() == 1)
        })
        .map(|(name, _)| {
            format!(
                "org.{name} uses the same vendor as every engineer, so its approval isn't an \
                 independent check; those changes need you"
            )
        })
        .collect();
    Ok(warnings)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn role(kind: RoleKind, staff: &str) -> Role {
        Role {
            kind,
            staff: vec![staff.into()],
            reports_to: founder(),
            escalate_to: None,
        }
    }

    fn org() -> BTreeMap<String, Role> {
        BTreeMap::from([
            ("svp".into(), role(RoleKind::Principal, "claude:opus")),
            ("lead".into(), role(RoleKind::Lead, "codex:mid")),
            ("sde1".into(), role(RoleKind::Engineer, "agy:flash")),
        ])
    }

    #[test]
    fn entry_levels_are_the_bottom_of_a_ladder() {
        let mut roles = org();
        // One engineer and no ladder: nothing to start below.
        assert_eq!(entry_levels(&roles).len(), 0);
        roles.insert("sde2".into(), role(RoleKind::Engineer, "codex:big"));
        roles.get_mut("sde1").unwrap().escalate_to = Some("sde2".into());
        assert_eq!(entry_levels(&roles), ["sde1"]);
    }

    fn run(org: &BTreeMap<String, Role>) -> Result<Vec<String>, String> {
        check(
            org,
            |c| ["claude", "codex", "agy"].contains(&c),
            |c| c != "claude",
            ToString::to_string,
        )
    }

    fn broken(change: impl FnOnce(&mut BTreeMap<String, Role>)) -> String {
        let mut roles = org();
        change(&mut roles);
        run(&roles).unwrap_err()
    }

    fn edit(roles: &mut BTreeMap<String, Role>, name: &str, change: impl FnOnce(&mut Role)) {
        change(roles.get_mut(name).unwrap());
    }

    #[test]
    fn a_mixed_vendor_org_is_accepted() {
        assert_eq!(run(&org()), Ok(vec![]));
        assert_eq!(run(&BTreeMap::new()), Ok(vec![]));
    }

    #[test]
    fn each_rule_has_its_own_message() {
        let has = |text: String, part: &str| assert!(text.contains(part), "{text}");
        has(broken(|o| edit(o, "sde1", |r| r.staff.clear())), "no staff");
        has(
            broken(|o| edit(o, "sde1", |r| r.staff = vec!["agy".into()])),
            "cli:model",
        );
        has(
            broken(|o| edit(o, "sde1", |r| r.staff = vec!["vim:x".into()])),
            "unknown CLI",
        );
        has(
            broken(|o| edit(o, "sde1", |r| r.staff = vec!["claude:x".into()])),
            "turn it on",
        );
        has(
            broken(|o| edit(o, "sde1", |r| r.reports_to = "nobody".into())),
            "unknown role",
        );
        has(
            broken(|o| edit(o, "lead", |r| r.reports_to = "lead".into())),
            "loop",
        );
        has(
            broken(|o| edit(o, "lead", |r| r.escalate_to = Some("sde1".into()))),
            "only engineers",
        );
        has(
            broken(|o| edit(o, "sde1", |r| r.escalate_to = Some("lead".into()))),
            "not an engineer",
        );
        has(broken(|o| drop(o.remove("svp"))), "at least one principal");
        has(
            broken(|o| {
                for (name, up) in [("a", "founder"), ("b", "a"), ("c", "b"), ("d", "c")] {
                    let mut r = role(RoleKind::Manager, "codex:x");
                    r.reports_to = up.into();
                    o.insert(name.into(), r);
                }
                edit(o, "sde1", |r| r.reports_to = "d".into());
            }),
            "levels",
        );
    }

    #[test]
    fn one_vendor_for_coding_and_approving_is_flagged() {
        let mut roles = org();
        edit(&mut roles, "lead", |r| r.staff = vec!["agy:pro".into()]);
        let warnings = run(&roles).unwrap();
        assert!(warnings[0].contains("org.lead"), "{warnings:?}");
    }

    #[test]
    fn work_goes_to_the_first_available_staff_member() {
        let mut r = role(RoleKind::Engineer, "agy:flash");
        r.staff.push("codex:small".into());
        assert_eq!(assign(&r, |_| true), Some(("agy", "flash")));
        assert_eq!(assign(&r, |c| c != "agy"), Some(("codex", "small")));
        assert_eq!(assign(&r, |_| false), None);
    }
}
