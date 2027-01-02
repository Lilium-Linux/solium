//! `fullscreen`: what a fullscreen window covers, and what it gets once it
//! has its monitor to itself.

use super::read;
use crate::{
    effect::rules::Glob,
    owner::{Policy, Rule},
    script::doc::Doc,
    stack::Covers,
};

/// The words `content_type` takes, as `content_type` on a window's row says
/// them.
const CONTENT: [&str; 4] = ["game", "video", "photo", "none"];

/// Read the section: `covers`, `"top"` or `"none"`; `scanout` and `tearing`,
/// on or off; and `rules`, one application's own. What it does not know is
/// named in the log and the default kept, a rule's alone when it is a rule's.
/// `script::tests::the_shipped_fullscreen_setting_reaches_the_compositor`,
/// `tests::a_rule_is_read_key_by_key_and_one_that_cannot_be_is_left_out`.
pub(crate) fn parse(options: &Doc) -> (Covers, Policy) {
    let mut covers = Covers::default();
    if let Doc::Text(name) = options.get("covers") {
        match Covers::named(name) {
            Some(named) => covers = named,
            None => tracing::warn!(
                covers = %name,
                "fullscreen.covers is \"top\" or \"none\"; keeping the default"
            ),
        }
    }
    let shipped = Policy::default();
    let policy = Policy {
        scanout: read::flag(options, "scanout").unwrap_or(shipped.scanout),
        tearing: read::flag(options, "tearing").unwrap_or(shipped.tearing),
        rules: options
            .get("rules")
            .list()
            .iter()
            .enumerate()
            .filter_map(|(index, row)| match rule(row) {
                Ok(rule) => Some(rule),
                Err(why) => {
                    tracing::warn!(rule = index + 1, %why, "a fullscreen rule was left out");
                    None
                }
            })
            .collect(),
    };
    (covers, policy)
}

/// One of `rules`: which windows it is for, and what they get.
fn rule(row: &Doc) -> Result<Rule, String> {
    if !matches!(row, Doc::Table(_)) {
        return Err(read::not_a(row, "table"));
    }
    let app_id = match read::text(row, "app_id")? {
        Some(name) if name.is_empty() || name.strip_suffix('*').unwrap_or(&name).contains('*') => {
            return Err(format!(
                "app_id {name:?} is not a name, \"*\" or a prefix ending in *"
            ));
        }
        name => name.map(|name| Glob::parse(&name)),
    };
    let content = match read::text(row, "content_type")? {
        Some(named) if !CONTENT.contains(&named.as_str()) => {
            return Err(format!(
                "content_type {named:?} is not one of {}",
                CONTENT.join(", ")
            ));
        }
        named => named,
    };
    if app_id.is_none() && content.is_none() {
        return Err("it names no window: give it an app_id or a content_type".to_owned());
    }
    Ok(Rule {
        app_id,
        content,
        scanout: read::flag(row, "scanout"),
        tearing: read::flag(row, "tearing"),
        vrr: read::flag(row, "vrr"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script::doc::tests::doc;

    /// **A rule is read key by key**, and one that names no window, or names
    /// it with something that cannot match, is left out alone.
    #[test]
    fn a_rule_is_read_key_by_key_and_one_that_cannot_be_is_left_out() {
        let (covers, policy) = parse(&doc(r#"{
            covers = "none", scanout = false, tearing = false,
            rules = {
                { app_id = "steam_app_*", vrr = true, tearing = true },
                { vrr = false },
                { app_id = "a*b", vrr = false },
                { content_type = "film", scanout = true },
                { content_type = "video", scanout = true },
            },
        }"#));
        assert_eq!(covers, Covers::Nothing);
        assert_eq!(
            policy,
            Policy {
                scanout: false,
                tearing: false,
                rules: vec![
                    Rule {
                        app_id: Some(Glob::Prefix("steam_app_".to_owned())),
                        vrr: Some(true),
                        tearing: Some(true),
                        ..Rule::default()
                    },
                    Rule {
                        content: Some("video".to_owned()),
                        scanout: Some(true),
                        ..Rule::default()
                    },
                ],
            }
        );
        assert_eq!(parse(&Doc::Nil), (Covers::Top, Policy::default()));
    }
}
