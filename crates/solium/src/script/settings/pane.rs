//! `pane_build`, `pane_change` and `loading`: how long a frame may spend
//! building frames for a new pane style, how one window's frame gives way to
//! another style's, and what a window shows before its application has.

use std::time::Duration;

use super::read;
use crate::effect::rules::Fade;
use crate::script::Loading;
use crate::script::doc::Doc;

/// `pane_build`: a number of milliseconds, 0 or more. `None` when left out,
/// or of the wrong kind, which the log names: what it was is kept.
pub(crate) fn build_budget(millis: &Doc) -> Option<Duration> {
    time(millis, "pane_build")
}

/// `close_patience`: how long an application asked to close has to answer
/// (#231), read as `pane_build` is.
pub(crate) fn close_patience(millis: &Doc) -> Option<Duration> {
    time(millis, "close_patience")
}

fn time(millis: &Doc, section: &str) -> Option<Duration> {
    let time = match millis {
        Doc::Nil => return None,
        Doc::Int(whole) => u64::try_from(*whole).ok().map(Duration::from_millis),
        Doc::Num(part) if part.is_finite() && *part >= 0.0 => {
            Some(Duration::from_secs_f64(part / 1000.0))
        }
        _ => None,
    };
    if time.is_none() {
        tracing::warn!(
            section,
            ?millis,
            "a number of milliseconds, 0 or more; keeping what it was"
        );
    }
    time
}

/// `pane_change`: `{ duration = <ms>, easing = "<curve>" }`, as an effect
/// rule's `fade`, or `false` for at once. `None` when left out, or when it
/// cannot be read, which the log names: what it was is kept.
/// `script::tests::settings::sol_pane_change_hands_over_how_a_window_changes_style`.
pub(crate) fn change(options: &Doc) -> Option<Option<Fade>> {
    if matches!(options, Doc::Nil) {
        return None;
    }
    match crate::effect::rules::read_fade(options) {
        Ok(fade) => Some(fade.filter(|fade| !fade.duration.is_zero())),
        Err(why) => {
            tracing::warn!(
                why,
                "pane_change is read as a rule's `fade`; keeping what it was"
            );
            None
        }
    }
}

/// `loading`. A number or flag of the wrong kind refuses the section, in the
/// words Lua's conversions use; `scene` that is not text is read as left out.
pub(crate) fn loading(options: &Doc) -> Result<Loading, String> {
    let mut loading = Loading::default();
    if let Some(millis) = read::whole::<u64>(options, "patience", "u64")? {
        loading.patience = Duration::from_millis(millis);
    }
    if let Some(reserves) = read::flag(options, "reserves_a_slot") {
        loading.reserves_a_slot = reserves;
    }
    if let Some(decorated) = read::flag(options, "decorated") {
        loading.decorated = decorated;
    }
    if let Some(millis) = read::whole::<u64>(options, "fade", "u64")? {
        loading.fade = Duration::from_millis(millis);
    }
    if let Doc::Text(scene) = options.get("scene") {
        loading.scene = Some(scene.clone());
    }
    Ok(loading)
}
