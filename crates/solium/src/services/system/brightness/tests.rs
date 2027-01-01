//! The backlight against a folder and a logind of the test's own: no panel
//! is anywhere near.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use super::{
    super::bus::tests::{Said, Stand, WITHIN},
    *,
};
use crate::services::{notifications::server::lock, system::tree};

/// A folder as the kernel's, with a panel of 1000 steps and a worse one.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "solium-backlight-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        let folder = Self(path);
        folder.panel("acpi_video0", "firmware", 1000, 500);
        folder.panel("raw0", "raw", 7, 3);
        folder
    }

    fn panel(&self, name: &str, kind: &str, most: u32, now: u32) {
        let panel = self.0.join(name);
        std::fs::create_dir_all(&panel).expect("a panel");
        for (file, value) in [
            ("type", kind.to_owned()),
            ("max_brightness", most.to_string()),
            ("brightness", now.to_string()),
        ] {
            std::fs::write(panel.join(file), value + "\n").expect("written");
        }
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A logind that takes its time over each level.
fn logind(takes: Duration) -> Stand {
    let stand = Stand::new(LOGIND, []);
    stand.answers("SetBrightness", move |_, _| {
        std::thread::sleep(takes);
        Said::Values(Vec::new())
    });
    stand
}

fn levels(stand: &Stand, panel: &str) -> Vec<f64> {
    lock(&stand.inner)
        .heard
        .iter()
        .filter(|(method, _, args)| {
            method == "SetBrightness" && tree::as_str(tree::unwrap(&args[1])) == panel
        })
        .filter_map(|(_, _, args)| tree::number(tree::unwrap(&args[2])))
        .collect()
}

fn wait(mut done: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + WITHIN;
    while !done() {
        assert!(std::time::Instant::now() < deadline, "it never came");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn next(backlight: &Backlight) -> View {
    match backlight.facts.recv_timeout(WITHIN) {
        Ok(Fact::View(view)) => *view,
        other => panic!("{other:?}"),
    }
}

fn set(backlight: &Backlight, data: &str) {
    backlight
        .set(&Json::parse(data).expect("JSON"))
        .expect("set");
}

/// The firmware's own panel is the one `level` is of.
#[test]
fn the_panel_its_firmware_vouches_for_comes_first() {
    let folder = Folder::new();
    let backlight = Backlight::start(None, folder.0.clone(), false).expect("started");
    let seen = next(&backlight);
    assert!(seen.available);
    assert_eq!(seen.values["level"], Json::Number(0.5));
    assert_eq!(seen.list("panels")[1]["id"], Json::Text("raw0".to_owned()));
    // No bus to set it over: refused, and the level shown is the real one.
    set(&backlight, r#"{"value":1}"#);
    assert_eq!(next(&backlight).values["level"], Json::Number(1.0));
    wait(|| {
        backlight
            .facts
            .try_iter()
            .any(|fact| matches!(fact, Fact::Failed { error, .. } if error == "unavailable"))
    });
}

/// **However many levels an animation asks for, each call sets the newest**,
/// and the last is the last: a panel slower than the animation is never
/// behind a queue of it.
#[test]
fn only_the_newest_of_many_levels_is_set() {
    let folder = Folder::new();
    let stand = logind(Duration::from_millis(20));
    let bus = Some(Some(stand.address.clone()));
    let backlight = Backlight::start(bus, folder.0.clone(), false).expect("started");
    next(&backlight);
    for step in 0..=200 {
        let level = 0.5 + f64::from(step) / 400.0;
        set(
            &backlight,
            &format!(r#"{{"id":"acpi_video0","value":{level}}}"#),
        );
    }
    wait(|| levels(&stand, "acpi_video0").last() == Some(&1000.0));
    let set = levels(&stand, "acpi_video0");
    assert!(set.len() < 50, "{} calls", set.len());
    assert!(set.is_sorted(), "{set:?}");
    assert!(levels(&stand, "raw0").is_empty());
}

#[test]
fn a_panel_is_never_turned_all_the_way_off() {
    let folder = Folder::new();
    let stand = logind(Duration::ZERO);
    let bus = Some(Some(stand.address.clone()));
    let backlight = Backlight::start(bus, folder.0.clone(), false).expect("started");
    next(&backlight);
    set(&backlight, r#"{"value":0}"#);
    wait(|| levels(&stand, "raw0") == [1.0] && levels(&stand, "acpi_video0") == [1.0]);
}

/// A step of five hundredths is less than one of seven steps: a key pressed
/// still moves it by one.
#[test]
fn a_small_step_moves_a_panel_of_few_steps() {
    let panel = |name: &str, raw, most| Panel {
        name: name.to_owned(),
        raw,
        most,
        rank: 0,
    };
    let panels = [panel("few", 3, 7), panel("many", 500, 1000)];
    let mut wanted = BTreeMap::new();
    aim(&panels, &mut wanted, None, Level::By(0.05));
    assert_eq!((wanted["few"], wanted["many"]), (4, 550));
    // Each on top of the last, before any was set.
    aim(&panels, &mut wanted, None, Level::By(0.05));
    assert_eq!((wanted["few"], wanted["many"]), (5, 600));
    aim(&panels, &mut wanted, Some("few"), Level::By(-1.0));
    assert_eq!((wanted["few"], wanted["many"]), (1, 600));
}

/// What the laptop's own keys change is read when the kernel says so.
#[test]
fn a_level_changed_by_others_is_read() {
    let folder = Folder::new();
    let backlight = Backlight::start(None, folder.0.clone(), false).expect("started");
    next(&backlight);
    folder.panel("acpi_video0", "firmware", 1000, 250);
    backlight.say.send(Heard::Changed).expect("said");
    assert_eq!(next(&backlight).values["level"], Json::Number(0.25));
}
