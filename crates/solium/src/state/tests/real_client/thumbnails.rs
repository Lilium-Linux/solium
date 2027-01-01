//! What a scene's `Thumbnail` shows, and what none ever does: a stand-in
//! scene's items, as a pass asks for their pictures.

use super::*;
use crate::qml::region::Region;
use crate::scripted::SurfaceId;
use crate::thumbnail::Subject;

/// An item of 100 by 50 at (10, 20) that pictures `subject`.
fn item(id: u32, subject: Subject) -> Region {
    let (x, y, w, h) = (10.0, 20.0, 100.0, 50.0);
    Region {
        id,
        name: String::new(),
        material: None,
        revision: 0,
        picture: Some(subject),
        under: [0.0; 4],
        card: 0.0,
        size: (w, h).into(),
        corners: [
            (x, y).into(),
            (x + w, y).into(),
            (x + w, y + h).into(),
            (x, y + h).into(),
        ],
        radii: solium_effects::fragment::Corners::all(0.0),
        opacity: 1.0,
        own_opacity: 1.0,
        clip: None,
    }
}

/// An item, and the size it was told of what it pictures.
type Told = (u32, Option<(i32, i32)>);

/// A scene over `on` with these items, read and told as a pass does; the
/// surface, and what it was told.
fn pass(fixture: &mut Fixture, on: &str, items: Vec<Region>) -> (SurfaceId, Vec<Told>) {
    let state = &mut fixture.state;
    if state.surfaces.named("shell").is_none() {
        let _ = state
            .surfaces
            .declare(crate::scripted::Declaration::for_test(
                "shell",
                std::path::PathBuf::from("/nonexistent/shell.qml"),
                crate::scripted::Layer::Top,
                crate::scripted::On::Monitor(on.to_owned()),
            ));
        let id = state.surfaces.named("shell").expect("declared");
        state
            .surfaces
            .get_mut(id)
            .expect("live")
            .stand_in(crate::scripted::Stand::solid());
    }
    let id = state.surfaces.named("shell").expect("declared");
    state
        .surfaces
        .get_mut(id)
        .and_then(crate::scripted::Surface::stand_mut)
        .expect("a stand-in")
        .regions = vec![(on.to_owned(), Some(items))];
    state.read_regions();
    state.tell_thumbnails(true);
    let told = std::mem::take(
        &mut state
            .surfaces
            .get_mut(id)
            .and_then(crate::scripted::Surface::stand_mut)
            .expect("a stand-in")
            .shown,
    );
    (
        id,
        told.into_iter()
            .map(|(item, of)| (item, of.map(|size| (size.w, size.h))))
            .collect(),
    )
}

/// A window that has drawn something, its number and its pane's size.
fn drawn_window(fixture: &mut Fixture) -> (u64, (i32, i32)) {
    let (pane, window) = one_window(fixture);
    let (_, surface) = kept(fixture, &window);
    commit_buffer(&fixture.client, &fixture.qh, &surface, 640, 400);
    pump_all(fixture);
    let size = fixture.state.pane_outer_of(pane).expect("it is here").size;
    (pane.get(), (size.w, size.h))
}

fn monitor_of(fixture: &Fixture) -> String {
    let output = fixture.state.space.outputs().next().expect("a monitor");
    output.name()
}

/// **A thumbnail hears how large its window is**, its frame with it, once and
/// not again while nothing changed, and that there is no picture of a window
/// that is not there.
#[test]
fn a_thumbnail_hears_how_large_its_window_is() {
    fx2_fixture!(fixture, "thumbnails-size");
    let on = monitor_of(&fixture);
    let (window, size) = drawn_window(&mut fixture);
    let items = vec![
        item(1, Subject::Window(window)),
        item(2, Subject::Window(window + 100)),
    ];
    let (_, told) = pass(&mut fixture, &on, items.clone());
    assert_eq!(told, [(1, Some(size))]);
    let (_, told) = pass(&mut fixture, &on, items);
    assert_eq!(told, [], "told once");
}

/// **Only an item that is drawn wants its picture**: a hidden one, and one
/// clipped away, cost no capture, and a desktop with none asks nothing.
#[test]
fn only_an_item_that_is_drawn_wants_its_picture() {
    fx2_fixture!(fixture, "thumbnails-wanted");
    let on = monitor_of(&fixture);
    assert!(!fixture.state.wants_pictures());
    let (window, _) = drawn_window(&mut fixture);
    let hidden = Region {
        opacity: 0.0,
        ..item(2, Subject::Monitor(on.clone()))
    };
    let clipped = Region {
        clip: Some(Rectangle::new((500.0, 0.0).into(), (10.0, 10.0).into())),
        ..item(3, Subject::Monitor(on.clone()))
    };
    let shown = item(1, Subject::Window(window));
    let (id, _) = pass(&mut fixture, &on, vec![shown, hidden, clipped]);
    assert!(fixture.state.wants_pictures());
    assert_eq!(
        fixture.state.thumbnails_shown(),
        [((id, on, 1), Subject::Window(window))]
    );
}

fn private(fixture: &mut Fixture, id: u64, on: bool) {
    fixture.state.apply(crate::script::Outcome {
        commands: vec![crate::script::Command::Private { id, on }],
        ..crate::script::Outcome::default()
    });
}

/// **A private window is in no thumbnail**: not one of itself, nor in its
/// workspace's; and let in again, it is.
#[test]
fn a_private_window_is_in_no_thumbnail() {
    fx2_fixture!(fixture, "thumbnails-private");
    let on = monitor_of(&fixture);
    let (window, size) = drawn_window(&mut fixture);
    declare(&mut fixture, &on, &[(window, "one")]);
    let items = vec![item(1, Subject::Window(window))];
    let _ = pass(&mut fixture, &on, items.clone());
    assert_eq!(fixture.state.workspace_panes("one").len(), 1);
    private(&mut fixture, window, true);
    let (_, told) = pass(&mut fixture, &on, items.clone());
    assert_eq!(told, [(1, None)]);
    assert!(fixture.state.thumbnails_shown().is_empty());
    assert!(fixture.state.workspace_panes("one").is_empty());
    private(&mut fixture, window, false);
    let (_, told) = pass(&mut fixture, &on, items);
    assert_eq!(told, [(1, Some(size))]);
}

/// The monitor's workspaces `one` and `two`, and which window is on which.
fn declare(fixture: &mut Fixture, on: &str, windows: &[(u64, &str)]) {
    use crate::models::workspaces::{Arrangement, Declared, Group, Workspace};
    let workspace = |id: &str| Workspace {
        id: id.to_owned(),
        name: id.to_owned(),
        col: 0,
        row: 0,
        hidden: false,
    };
    fixture.state.workspaces = Some(Declared {
        arrangement: Arrangement {
            kind: "row".to_owned(),
            columns: 2,
            rows: 1,
        },
        groups: vec![Group {
            id: "group".to_owned(),
            monitors: vec![on.to_owned()],
            showing: vec!["two".to_owned()],
            workspaces: vec![workspace("one"), workspace("two")],
        }],
        windows: windows
            .iter()
            .map(|(id, on)| (*id, vec![(*on).to_owned()]))
            .collect(),
    });
}

/// **A workspace is pictured with its own windows**, in view or not, over the
/// whole of its monitors; one that is not declared has no picture.
#[test]
fn a_workspace_is_pictured_with_its_own_windows() {
    fx2_fixture!(fixture, "thumbnails-workspace");
    let on = monitor_of(&fixture);
    let (window, _) = drawn_window(&mut fixture);
    declare(&mut fixture, &on, &[(window, "one")]);
    let state = &fixture.state;
    let output = state.space.outputs().next().expect("a monitor");
    let screen = state.space.output_geometry(output).expect("placed");
    let on_it = |id: &str| -> Vec<u64> {
        state
            .workspace_panes(id)
            .into_iter()
            .map(crate::pane::PaneId::get)
            .collect()
    };
    assert_eq!(on_it("one"), [window]);
    assert!(on_it("two").is_empty());
    let pictured = |id: &str| state.pictured(&Subject::Workspace(id.to_owned()));
    assert_eq!(pictured("one"), Some(screen.size));
    assert_eq!(pictured("three"), None);
}

/// **A scene that pictures a monitor is in no monitor's picture**, which would
/// hold itself; one that pictures a window is in them.
#[test]
fn a_scene_that_pictures_a_monitor_is_in_no_monitors_picture() {
    fx2_fixture!(fixture, "thumbnails-itself");
    let on = monitor_of(&fixture);
    let (window, _) = drawn_window(&mut fixture);
    let output = fixture.state.space.outputs().next().expect("one").clone();
    for (subject, itself) in [
        (Subject::Window(window), false),
        (Subject::Monitor(on.clone()), true),
        (Subject::Workspace("one".to_owned()), true),
    ] {
        let (id, _) = pass(&mut fixture, &on, vec![item(1, subject.clone())]);
        assert_eq!(
            fixture.state.pictures_a_monitor(id, &output),
            itself,
            "{subject:?}"
        );
    }
}

/// **Nothing is pictured behind the lock**, whatever a scene shows, and it is
/// back with the session.
#[test]
fn nothing_is_pictured_behind_the_lock() {
    fx2_fixture!(fixture, "thumbnails-lock");
    let on = monitor_of(&fixture);
    let (window, size) = drawn_window(&mut fixture);
    let items = vec![
        item(1, Subject::Window(window)),
        item(2, Subject::Monitor(on.clone())),
    ];
    let _ = pass(&mut fixture, &on, items.clone());
    fixture.state.lock_natively();
    let (_, told) = pass(&mut fixture, &on, items.clone());
    assert_eq!(told, [(1, None), (2, None)]);
    assert!(fixture.state.thumbnails_shown().is_empty());
    fixture.state.lock = None;
    let (_, told) = pass(&mut fixture, &on, items);
    assert_eq!(told.first(), Some(&(1, Some(size))));
}
