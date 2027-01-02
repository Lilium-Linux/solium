//! What a scene's `Thumbnail` shows, and what none ever does: a stand-in
//! scene's items, as a pass asks for their pictures.

use super::*;
use crate::qml::region::{Region, Shown};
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
        instead: false,
        covers: false,
        texture: false,
        lent: false,
        part: None,
        size: (w, h).into(),
        corners: [
            (x, y).into(),
            (x + w, y).into(),
            (x + w, y + h).into(),
            (x, y + h).into(),
        ],
        radii: solium_effects::fragment::Corners::all(0.0),
        smoothing: 0.0,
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
            .map(|(item, of)| match of {
                Shown::At(place) => (item, Some((place.size.w, place.size.h))),
                Shown::Nothing | Shown::Closed => (item, None),
            })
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

/// **A material over a picture is drawn over it, and a live one reads it**:
/// of a scene's items each has under it the topmost window's picture painted
/// before it, and no picture painted after; not one of a monitor, which no
/// backdrop holds, nor one the scene draws itself, nor one with nothing in it.
#[test]
fn a_material_over_a_picture_is_drawn_over_it() {
    fx2_fixture!(fixture, "thumbnails-under-a-material");
    let on = monitor_of(&fixture);
    let (window, _) = drawn_window(&mut fixture);
    let plain = |id| Region {
        picture: None,
        ..item(id, Subject::Window(window))
    };
    let items = vec![
        plain(1),
        item(2, Subject::Window(window)),
        plain(3),
        item(4, Subject::Monitor(on.clone())),
        item(5, Subject::Window(window + 1000)),
        Region {
            texture: true,
            ..item(6, Subject::Window(window))
        },
        plain(7),
    ];
    let (id, _) = pass(&mut fixture, &on, items);
    let under = |item| fixture.state.regions.picture_under(id, &on, item);
    assert_eq!(under(1), None, "nothing is painted before it");
    assert_eq!(under(3), Some(2));
    assert_eq!(under(7), Some(2), "over the others it has no more");
}

/// Whether `window` is drawn where it is, and whether a press reaches it.
fn itself(fixture: &Fixture, window: u64) -> (bool, bool) {
    let state = &fixture.state;
    let pane = state.panes.by_script_id(window).expect("it is here").id();
    let outer = state.pane_outer_of(pane).expect("it is here");
    let middle = (
        f64::from(outer.loc.x + outer.size.w / 2),
        f64::from(outer.loc.y + outer.size.h / 2),
    );
    (
        state.drawn_id_at(pane, outer, state.clock.now()).shows(),
        state.window_under(middle.into()).is_some(),
    )
}

/// **A window an item is there instead of is drawn nowhere else**: in the
/// pass its item is there the window is not drawn and takes no press, whether
/// or not it is put away meanwhile, and a picture beside it changes nothing.
#[test]
fn a_window_an_item_is_there_instead_of_is_drawn_nowhere_else() {
    fx2_fixture!(fixture, "thumbnails-instead");
    let on = monitor_of(&fixture);
    let (window, _) = drawn_window(&mut fixture);
    let of = |instead| Region {
        instead,
        ..item(1, Subject::Window(window))
    };
    pass(&mut fixture, &on, vec![of(false)]);
    fixture.state.stand_items_in();
    assert_eq!(itself(&fixture, window), (true, true), "a picture of it");

    pass(&mut fixture, &on, vec![of(true)]);
    fixture.state.stand_items_in();
    assert_eq!(itself(&fixture, window), (false, false));
    let pane = fixture.state.panes.by_script_id(window).expect("here").id();
    fixture.state.minimize(pane);
    fixture.state.unminimize(pane);
    assert_eq!(
        itself(&fixture, window),
        (false, false),
        "shown again, it is still the item"
    );
}

/// **An item that is a texture has its picture though it is not drawn**, as
/// another draws it; **and its window goes only once it has it**, so there is
/// no frame with neither.
#[test]
fn a_window_lent_to_a_scene_goes_once_the_scene_has_it() {
    fx2_fixture!(fixture, "thumbnails-lent");
    let on = monitor_of(&fixture);
    let (window, _) = drawn_window(&mut fixture);
    let lent = Region {
        texture: true,
        instead: true,
        opacity: 0.0,
        ..item(1, Subject::Window(window))
    };
    let (id, _) = pass(&mut fixture, &on, vec![lent.clone()]);
    assert_eq!(
        fixture.state.thumbnails_shown(),
        [((id, on.clone(), 1), Subject::Window(window))]
    );
    fixture.state.stand_items_in();
    assert_eq!(
        itself(&fixture, window),
        (true, true),
        "nothing to draw yet"
    );

    fixture.state.lent.stand_in(Subject::Window(window));
    pass(&mut fixture, &on, vec![lent]);
    fixture.state.stand_items_in();
    assert_eq!(itself(&fixture, window), (false, false));
}

/// **An item hears that its window has closed**, and not only that there is
/// no picture, as there is none of a private one: a scene that was lent the
/// picture keeps the last of it only for a window that closed.
#[test]
fn an_item_hears_that_its_window_has_closed() {
    fx2_fixture!(fixture, "thumbnails-closed");
    let on = monitor_of(&fixture);
    let (pane, window) = one_window(&mut fixture);
    let (toplevel, surface) = kept(&fixture, &window);
    commit_buffer(&fixture.client, &fixture.qh, &surface, 640, 400);
    pump_all(&mut fixture);
    let items = vec![item(1, Subject::Window(pane.get()))];
    let heard = |fixture: &mut Fixture| {
        let (id, _) = pass(fixture, &on, items.clone());
        let regions = &fixture.state.regions;
        let told = regions.of(id, &on).first().map(|held| held.pictured);
        (told.flatten().is_some(), fixture.state.closed(&items[0]))
    };
    assert_eq!(heard(&mut fixture), (true, false));
    private(&mut fixture, pane.get(), true);
    assert_eq!(heard(&mut fixture), (false, false), "private");
    private(&mut fixture, pane.get(), false);
    assert_eq!(heard(&mut fixture), (true, false));
    toplevel.destroy();
    pump_all(&mut fixture);
    fixture.state.sync_panes();
    assert_eq!(heard(&mut fixture), (false, true), "closed");
}

/// **A window an item is there instead of may have the keyboard**, as one that
/// opens does, and not once it is put away.
#[test]
fn a_window_an_item_is_there_instead_of_may_have_the_keyboard() {
    fx2_fixture!(fixture, "thumbnails-instead-keyboard");
    let on = monitor_of(&fixture);
    let (window, _) = drawn_window(&mut fixture);
    let item = Region {
        instead: true,
        ..item(1, Subject::Window(window))
    };
    pass(&mut fixture, &on, vec![item]);
    fixture.state.stand_items_in();
    let pane = fixture.state.panes.by_script_id(window).expect("here").id();
    assert!(!itself(&fixture, window).0, "the item is there instead");
    assert!(fixture.state.pane_on_stage(pane));
    fixture.state.minimize(pane);
    assert!(!fixture.state.pane_on_stage(pane));
}

/// **A window is back in its place in the frame its item goes**, hidden, gone
/// or with no picture to show, and not wherever something was still moving it.
#[test]
fn a_window_is_back_in_its_place_in_the_frame_its_item_goes() {
    fx2_fixture!(fixture, "thumbnails-instead-back");
    let on = monitor_of(&fixture);
    let (window, _) = drawn_window(&mut fixture);
    let of = |opacity| Region {
        instead: true,
        opacity,
        ..item(1, Subject::Window(window))
    };
    for left in [vec![of(0.0)], Vec::new()] {
        pass(&mut fixture, &on, vec![of(1.0)]);
        fixture.state.stand_items_in();
        assert_eq!(itself(&fixture, window), (false, false));
        let pane = fixture.state.panes.by_script_id(window).expect("here");
        let real = fixture.state.pane_outer(pane);
        let mut aside = crate::present::Frame::real(real);
        aside.rect.loc.x += 300.0;
        crate::present::from(
            pane,
            real,
            aside,
            fixture.state.clock.now(),
            std::time::Duration::from_secs(1),
            crate::present::Curve::default(),
            None,
        );
        pass(&mut fixture, &on, left);
        fixture.state.stand_items_in();
        assert_eq!(itself(&fixture, window), (true, true));
        let pane = fixture.state.panes.by_script_id(window).expect("here");
        assert!(!crate::present::playing(pane, fixture.state.clock.now()));
    }
}

/// **A thumbnail hears where its window is, in its own scene.**
#[test]
fn a_thumbnail_hears_where_its_window_is() {
    fx2_fixture!(fixture, "thumbnails-place");
    let on = monitor_of(&fixture);
    let (window, _) = drawn_window(&mut fixture);
    let (id, _) = pass(&mut fixture, &on, vec![item(1, Subject::Window(window))]);
    let pane = fixture.state.panes.by_script_id(window).expect("here");
    let outer = fixture.state.pane_outer(pane);
    let screen = fixture.state.space.outputs().next().cloned();
    let corner = screen
        .and_then(|output| fixture.state.space.output_geometry(&output))
        .expect("a monitor")
        .loc;
    let held = fixture.state.regions.of(id, &on);
    assert_eq!(
        held[0].pictured,
        Some(Rectangle::new(outer.loc - corner, outer.size))
    );
}

/// **A picture is cut as its item eases**: `Solium.smoothing` changed, and
/// nothing else, is in the shape the picture is drawn through.
#[test]
fn a_picture_is_cut_as_its_item_eases() {
    fx2_fixture!(fixture, "thumbnails-eased");
    let on = monitor_of(&fixture);
    let (window, _) = drawn_window(&mut fixture);
    let output = fixture.state.space.outputs().next().expect("one").clone();
    for smoothing in [0.0, 0.5] {
        let eased = Region {
            smoothing,
            radii: solium_effects::fragment::Corners::all(8.0),
            ..item(1, Subject::Window(window))
        };
        let (id, _) = pass(&mut fixture, &on, vec![eased]);
        let placed = fixture.state.region_at(id, &output, 1).expect("drawn");
        let shape = crate::render::picture_shape(&placed, placed.bounds.size, 1.0);
        assert!((f64::from(shape.smoothing) - smoothing).abs() < 1e-6);
    }
}
