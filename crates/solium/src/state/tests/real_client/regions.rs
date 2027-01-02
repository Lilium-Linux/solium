//! What the compositor draws for an item of a hosted scene (#199): a stand-in
//! scene's regions, resolved as a pass resolves them.

use super::*;
use crate::effect::plan::{Owner, Slots};
use crate::effect::rules::{Origin, Slot};
use crate::qml::region::Region;
use crate::scripted::SurfaceId;
use solium_effects::fragment::Corners;

/// A region `name` of 100 by 50 at (10.25, 20), its radius 8, drawn behind by
/// `material` (JSON).
fn region(id: u32, name: &str, material: Option<&str>, revision: u64) -> Region {
    let (x, y, w, h) = (10.25, 20.0, 100.0, 50.0);
    Region {
        id,
        name: name.to_owned(),
        material: material.map(|material| format!("{{\"material\":{material}}}")),
        revision,
        picture: None,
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
        radii: Corners::all(8.0),
        smoothing: 0.0,
        opacity: 1.0,
        own_opacity: 1.0,
        clip: None,
    }
}

/// The surface `shell`, on top, on the monitor `on`, its scene a stand-in.
fn shell(fixture: &mut Fixture, on: &str) -> SurfaceId {
    let _ = fixture
        .state
        .surfaces
        .declare(crate::scripted::Declaration::for_test(
            "shell",
            std::path::PathBuf::from("/nonexistent/shell.qml"),
            crate::scripted::Layer::Top,
            crate::scripted::On::Monitor(on.to_owned()),
        ));
    let id = fixture.state.surfaces.named("shell").expect("declared");
    fixture
        .state
        .surfaces
        .get_mut(id)
        .expect("live")
        .stand_in(crate::scripted::Stand::solid());
    id
}

fn stand(fixture: &mut Fixture, id: SurfaceId) -> &mut crate::scripted::Stand {
    fixture
        .state
        .surfaces
        .get_mut(id)
        .and_then(crate::scripted::Surface::stand_mut)
        .expect("a stand-in")
}

/// The scene's regions are `regions` now, and a pass resolves them.
fn pass(fixture: &mut Fixture, id: SurfaceId, on: &str, regions: Vec<Region>) -> Slots {
    stand(fixture, id).regions = vec![(on.to_owned(), Some(regions))];
    fixture.state.read_regions();
    resolved(fixture)
}

const ON: &str = "fx2-regions";

/// **A material is drawn behind its item**: one slot behind the region, its
/// box the item's own, its radii with it, and its place on the monitor where
/// the scene draws the item this frame, moved with it in the very next pass;
/// a hidden item has none.
#[test]
fn a_material_is_drawn_behind_its_item() {
    fx2_fixture!(fixture, "regions");
    fixture_effects(&mut fixture.state);
    fixture.state.apply_effects(Ok(Vec::new()));
    let id = shell(&mut fixture, ON);
    let owner = Owner::Region(id, ON.to_owned(), 7);
    let card = region(7, "card", Some(r#""blur""#), 1);
    let slots = pass(&mut fixture, id, ON, vec![card.clone()]);
    let key = slots.key(&owner, Slot::Behind).expect("a slot behind it");
    assert_eq!(key.origin, Origin::Material);
    assert_eq!(slots.wants().count(), 1, "and nothing else");
    let place = slots.places(&owner, Slot::Behind)[0].clone();
    assert_eq!(place.monitor, ON);
    assert_eq!(place.part.radii, [8.0; 4], "its radii are not its scene's");
    let mut moved = card.clone();
    for corner in &mut moved.corners {
        corner.x += 33.0;
    }
    let slots = pass(&mut fixture, id, ON, vec![moved]);
    let now = slots.places(&owner, Slot::Behind)[0].clone();
    assert_eq!(now.screen.loc.x - place.screen.loc.x, 33);
    assert_eq!(slots.key(&owner, Slot::Behind), Some(key));
    let hidden = Region {
        opacity: 0.0,
        ..card.clone()
    };
    assert!(pass(&mut fixture, id, ON, vec![hidden]).is_empty());
    let clipped = Region {
        clip: Some(Rectangle::new((500.0, 0.0).into(), (10.0, 10.0).into())),
        ..card
    };
    assert!(pass(&mut fixture, id, ON, vec![clipped]).is_empty());
}

/// **With no region nothing is asked of a frame**: a desktop with a hosted
/// scene and no material resolves no slot and gathers no fact.
#[test]
fn with_no_region_nothing_is_asked_of_a_frame() {
    fx2_fixture!(fixture, "regions-none");
    fixture_effects(&mut fixture.state);
    fixture.state.effect_settings.client_blur = None;
    fixture.state.apply_effects(Ok(Vec::new()));
    let _ = shell(&mut fixture, "fx2-regions-none");
    fixture.state.read_regions();
    assert!(fixture.state.regions.is_empty());
    let slots = resolved(&mut fixture);
    assert!(slots.is_empty());
    assert_eq!(slots.facts_gathered(), 0);
}

/// **A material whose param moves keeps its slot**: bound again under the
/// same key, so what is drawn is run again with the new value and never
/// blinks; another effect is another key, and a region gone takes its chain
/// with it.
#[test]
fn a_material_whose_param_moves_keeps_its_slot() {
    fx2_fixture!(fixture, "regions-param");
    fixture_effects(&mut fixture.state);
    fixture.state.apply_effects(Ok(Vec::new()));
    let on = "fx2-regions-param";
    let id = shell(&mut fixture, on);
    let owner = Owner::Region(id, on.to_owned(), 7);
    let bound = |fixture: &mut Fixture, material: &str, revision| {
        let slots = pass(
            fixture,
            id,
            on,
            vec![region(7, "card", Some(material), revision)],
        );
        let key = slots.key(&owner, Slot::Behind).expect("a slot");
        let hash = fixture.state.chains.get(key).expect("bound").params_hash;
        (key, hash)
    };
    let (key, hash) = bound(&mut fixture, r#"{"effect":"blur","offset":2}"#, 1);
    let (again, moved) = bound(&mut fixture, r#"{"effect":"blur","offset":4}"#, 2);
    assert_eq!(again, key);
    assert_ne!(moved, hash);
    let (other, _) = bound(&mut fixture, r#"{"effect":"glass"}"#, 3);
    assert_ne!(other, key);
    assert!(fixture.state.chains.get(key).is_none(), "the old one stays");
    let _ = pass(&mut fixture, id, on, Vec::new());
    assert!(fixture.state.regions.is_empty());
    assert!(fixture.state.chains.get(other).is_none());
}

/// **A user's rule replaces a material, or takes it away**, and says what is
/// behind an item that has a name and no material of its own.
#[test]
fn a_users_rule_replaces_a_material_or_takes_it_away() {
    fx2_fixture!(fixture, "regions-rule");
    fixture_effects(&mut fixture.state);
    let on = "fx2-regions-rule";
    let id = shell(&mut fixture, on);
    apply_rules(
        &mut fixture,
        r#"{ { match = { surface = "shell" }, part = "region:off", slot = "behind", effect = false },
             { match = { surface = "shell" }, part = "region:other", slot = "behind", effect = "shade" },
             { match = { surface = "elsewhere" }, part = "region:own", slot = "behind", effect = false } }"#,
    );
    let slots = pass(
        &mut fixture,
        id,
        on,
        vec![
            region(1, "off", Some(r#""blur""#), 1),
            region(2, "other", None, 0),
            region(3, "own", Some(r#""blur""#), 1),
        ],
    );
    let behind = |item| {
        slots
            .key(&Owner::Region(id, on.to_owned(), item), Slot::Behind)
            .map(|key| key.origin)
    };
    assert_eq!(
        (behind(1), behind(2), behind(3)),
        (None, Some(Origin::User), Some(Origin::Material))
    );
}

/// **A rule turns a material off over a fullscreen window**: `fullscreen`
/// is whether a window fills the region's monitor.
#[test]
fn a_rule_turns_a_material_off_over_a_fullscreen_window() {
    fx2_fixture!(fixture, "regions-full");
    fixture_effects(&mut fixture.state);
    let on = "fx2-regions-full";
    let id = shell(&mut fixture, on);
    let (_, window) = one_window(&mut fixture);
    apply_rules(
        &mut fixture,
        r#"{ { match = { fullscreen = true }, part = "region:card", slot = "behind", effect = false } }"#,
    );
    let owner = Owner::Region(id, on.to_owned(), 1);
    let card = || vec![region(1, "card", Some(r#""blur""#), 1)];
    let framed = pass(&mut fixture, id, on, card());
    fixture.state.fullscreen(&window, None);
    pump_all(&mut fixture);
    let filled = pass(&mut fixture, id, on, card());
    assert!(framed.key(&owner, Slot::Behind).is_some());
    assert!(filled.key(&owner, Slot::Behind).is_none());
}

/// **A material that does not bind is a problem and off**: named by its
/// surface and its region on the overlay, said once, and gone with the
/// mistake.
#[test]
fn a_material_that_does_not_bind_is_a_problem_and_off() {
    fx2_fixture!(fixture, "regions-wrong");
    fixture_effects(&mut fixture.state);
    fixture.state.apply_effects(Ok(Vec::new()));
    let on = "fx2-regions-wrong";
    let id = shell(&mut fixture, on);
    let listed = |fixture: &Fixture| -> Vec<String> {
        fixture
            .state
            .effects
            .problems()
            .iter()
            .filter(|each| each.effect == "material:shell/card")
            .map(|each| each.message.clone())
            .collect()
    };
    for (revision, material) in [
        (1, r#"{"passes":2}"#),
        (2, r#"{"effect":"blur","pases":2}"#),
        (3, r#"{"effect":"no-such-effect"}"#),
    ] {
        let wrong = region(7, "card", Some(material), revision);
        let slots = pass(&mut fixture, id, on, vec![wrong]);
        assert!(slots.is_empty(), "{material} is drawn");
        assert_eq!(listed(&fixture).len(), 1, "{material}");
    }
    let right = region(7, "card", Some(r#""blur""#), 4);
    assert!(!pass(&mut fixture, id, on, vec![right]).is_empty());
    assert_eq!(listed(&fixture), Vec::<String>::new());
}

/// **A material is bound again with the rules**: a reload, which reads every
/// effect again, leaves it drawn under the key it had.
#[test]
fn a_material_is_bound_again_with_the_rules() {
    fx2_fixture!(fixture, "regions-again");
    fixture_effects(&mut fixture.state);
    fixture.state.apply_effects(Ok(Vec::new()));
    let on = "fx2-regions-again";
    let id = shell(&mut fixture, on);
    let owner = Owner::Region(id, on.to_owned(), 7);
    let card = region(7, "card", Some(r#""blur""#), 1);
    let before = pass(&mut fixture, id, on, vec![card]);
    fixture.state.rebind_effects();
    let after = resolved(&mut fixture);
    let key = before.key(&owner, Slot::Behind).expect("bound");
    assert_eq!(after.key(&owner, Slot::Behind), Some(key));
    assert!(fixture.state.chains.get(key).is_some());
}

/// **An item hears that its material is drawn, and that it is not**: told
/// once when it will be there this frame, its programs compiled, and once
/// when it will not, before its scene is drawn; not told again in between.
#[test]
fn an_item_hears_that_its_material_is_drawn_and_that_it_is_not() {
    fx2_fixture!(fixture, "regions-told");
    fixture_effects(&mut fixture.state);
    fixture.state.apply_effects(Ok(Vec::new()));
    let on = "fx2-regions-told";
    let id = shell(&mut fixture, on);
    let card = region(7, "card", Some(r#""blur""#), 1);
    let slots = pass(&mut fixture, id, on, vec![card.clone()]);
    fixture.state.tell_regions_by(&slots, &|_, _| false);
    assert_eq!(stand(&mut fixture, id).told, [], "told before it compiled");
    fixture.state.tell_regions_by(&slots, &|_, _| true);
    fixture.state.tell_regions_by(&slots, &|_, _| true);
    assert_eq!(stand(&mut fixture, id).told, [(7, true)]);
    let none = Region {
        material: None,
        revision: 2,
        ..card
    };
    let slots = pass(&mut fixture, id, on, vec![none]);
    fixture.state.tell_regions_by(&slots, &|_, _| true);
    assert_eq!(stand(&mut fixture, id).told, [(7, true), (7, false)]);
}

/// **A region is placed where its surface is carried**, at its surface's
/// opacity, and a turned one in the upright box round it with its corners
/// kept.
#[test]
fn a_region_is_placed_where_its_surface_is_carried() {
    fx2_fixture!(fixture, "regions-at");
    let right = a_screen(&mut fixture.state, "fx2-regions-right", (1920, 0));
    fixture_effects(&mut fixture.state);
    fixture.state.apply_effects(Ok(Vec::new()));
    let on = "fx2-regions-right";
    let id = shell(&mut fixture, on);
    let mut card = region(7, "card", Some(r#""blur""#), 1);
    card.opacity = 0.5;
    let mut turned = region(8, "turned", Some(r#""blur""#), 1);
    turned.corners = [
        (100.0, 0.0).into(),
        (100.0, 100.0).into(),
        (50.0, 100.0).into(),
        (50.0, 0.0).into(),
    ];
    let slots = pass(&mut fixture, id, on, vec![card, turned]);
    let placed = fixture.state.region_at(id, &right, 7).expect("placed");
    assert!((placed.bounds.loc.x - 1930.25).abs() < 1e-9);
    assert!((placed.alpha - 0.5).abs() < 1e-6);
    assert!(placed.turned.is_none());
    let placed = fixture.state.region_at(id, &right, 8).expect("placed");
    assert_eq!(placed.turned.map(|corners| corners[0].x), Some(2020.0));
    assert_eq!((placed.bounds.size.w, placed.bounds.size.h), (50.0, 100.0));
    let place = &slots.places(&Owner::Region(id, on.to_owned(), 8), Slot::Behind)[0];
    assert_eq!(place.part.radii, [0.0; 4], "its upright box is not rounded");
}

/// **A region is on the pixels its scene is**: a scene whose corner falls
/// between two pixels of a monitor at 1.5 is drawn from the next whole one,
/// and what is drawn for its items goes with it.
#[test]
fn a_region_is_on_the_pixels_its_scene_is() {
    fx2_fixture!(fixture, "regions-pixels");
    let on = "fx2-regions-pixels";
    let screen = a_screen(&mut fixture.state, on, (1920, 0));
    let scale = smithay::output::Scale::Fractional(1.5);
    screen.change_current_state(None, None, Some(scale), None);
    let id = shell(&mut fixture, on);
    let mut across = |x: i32| {
        // In place: its stand-in stays.
        let _ = fixture
            .state
            .surfaces
            .declare(crate::scripted::Declaration::for_test(
                "shell",
                std::path::PathBuf::from("/nonexistent/shell.qml"),
                crate::scripted::Layer::Top,
                crate::scripted::On::Rect(Rectangle::new((x, 30).into(), (301, 200).into())),
            ));
        let plain = region(7, "plain", None, 1);
        let _ = pass(&mut fixture, id, on, vec![plain]);
        let placed = fixture.state.region_at(id, &screen, 7).expect("placed");
        // The item's own place, 10.25, is as it is.
        (placed.bounds.loc.x - 1920.0) * 1.5 - 10.25 * 1.5
    };
    // 21 by 1.5 is 31.5, drawn from 32; 20 is on a pixel already.
    let drawn = (across(1941), across(1940));
    assert!(
        (drawn.0 - 32.0).abs() < 1e-6 && (drawn.1 - 30.0).abs() < 1e-6,
        "{drawn:?}"
    );
}

/// A GPU that takes every run, keeping the smoothing and the shape it was
/// handed.
#[derive(Default)]
struct Keeps(Vec<(f32, u64)>);

impl crate::render::Runner for Keeps {
    fn begin(&mut self) {}
    fn run<'p>(
        &mut self,
        _pool: &mut crate::pool::Pool,
        _programs: &dyn Fn(u64) -> crate::effect::run::Lookup<'p>,
        _formats: Option<crate::pool::Formats>,
        _plan: &solium_effects::stage::Plan,
        _held: &mut crate::effect::run::Held,
        inputs: &crate::effect::run::Inputs<'_>,
        keys: &crate::effect::run::Keys,
    ) -> crate::effect::run::Outcome {
        self.0.push((inputs.smoothing, keys.shape));
        crate::effect::run::Outcome::Pending
    }
    fn end(&mut self) {}
    fn blank(
        &mut self,
        _pool: &mut crate::pool::Pool,
    ) -> Option<smithay::backend::renderer::gles::GlesTexture> {
        None
    }
}

/// **A change of the smoothing alone runs a generated material again**, with
/// the new value and another key for what is made of its shape; unchanged, it
/// is not run.
#[test]
fn a_change_of_smoothing_alone_runs_a_material_again() {
    fx2_fixture!(fixture, "regions-eased");
    fixture_effects(&mut fixture.state);
    fixture.state.apply_effects(Ok(Vec::new()));
    let on = "fx2-regions-eased";
    let id = shell(&mut fixture, on);
    let owner = Owner::Region(id, on.to_owned(), 7);
    let mut ran = |smoothing: f64| {
        let card = Region {
            smoothing,
            ..region(7, "card", Some(r#""shade""#), 1)
        };
        let mut slots = pass(&mut fixture, id, on, vec![card]);
        crate::render::record_boxes(&fixture.state, &mut slots);
        let key = slots.key(&owner, Slot::Behind).expect("a slot");
        let part = slots.boxed(&owner, Slot::Behind).expect("its box");
        let mut runner = Keeps::default();
        let Solium {
            store,
            effects,
            chains,
            memos,
            xrays,
            ..
        } = &mut fixture.state;
        let params = chains.get(key).expect("bound").params_hash;
        let mut cx = crate::render::RunCx {
            store,
            effects: &*effects,
            chains,
            masked: None,
            now: 0.0,
            moving: std::sync::Arc::default(),
            pass: 1,
            memos,
            xrays: &*xrays,
            motion: (std::time::Duration::ZERO, 0.0),
            waited: false,
            drawing: crate::drawing::Drawing::every(),
        };
        crate::render::run_slots(
            &mut cx,
            &mut crate::pool::Pool::new(0),
            &mut runner,
            &mut slots,
            &crate::effect::store::Drawn::default(),
            crate::render::Nest::Inner,
        );
        // As a run that left a result leaves it.
        fixture.state.store.slot_mut(&owner, Slot::Behind, key).ran(
            params,
            part.size(),
            part.smoothing,
        );
        runner.0
    };
    let first = ran(0.0);
    assert_eq!(first.len(), 1, "the premise: it is a generated material");
    assert!(ran(0.0).is_empty());
    let eased = ran(0.5);
    assert_eq!(eased.len(), 1);
    assert!((eased[0].0 - 0.5).abs() < 1e-6);
    assert_ne!(eased[0].1, first[0].1, "the shape it is made of");
}
