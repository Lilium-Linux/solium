//! One window's frame changing style while it is open (#234), against a real
//! client: whose frame is built again, where the client stays and what it is
//! told, what is drawn on the way, and that it all ends.

use super::*;
use crate::effect::{
    plan::{Owner, PaneSlot},
    rules::Slot,
};

/// A style folder reserving `top` and `side`, with one layer and, when given,
/// an `effects.toml`.
fn style(top: i32, side: i32, effects: &str) -> std::path::PathBuf {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let serial = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let style = std::env::temp_dir().join(format!("solium-styles-{}-{serial}", std::process::id()));
    std::fs::create_dir_all(&style).expect("a style folder");
    std::fs::write(
        style.join("Pane.qml"),
        format!(
            "import Solium\nPaneStyle {{\n    insets.top: {top}; insets.left: {side}; \
             insets.right: {side}; insets.bottom: {side}\n    \
             Layer {{ depth: \"frame\"; name: \"bar\"; source: \"Frame.qml\" }}\n}}\n"
        ),
    )
    .expect("writing the manifest");
    std::fs::write(
        style.join("Frame.qml"),
        "import QtQuick\nItem { property int insetTop: 0 }\n",
    )
    .expect("writing the layer");
    if !effects.is_empty() {
        std::fs::write(style.join("effects.toml"), effects).expect("writing its rules");
    }
    style
}

fn name(style: &std::path::Path) -> String {
    style.display().to_string()
}

/// A floating window at (600, 500) for a 400 by 300 client, framed in `style`.
fn floating(desk: &mut Desk, style: &str) -> Opened {
    let opened = desk.open_surface();
    let _buffer = commit_buffer(&desk.client, &desk.qh, &opened.surface, 400, 300);
    desk.pump();
    desk.state
        .decorations
        .set_style(&mut desk.state.panes, Some(style.to_owned()));
    desk.state
        .decorations
        .insert(&mut desk.state.panes, opened.pane, 400, 300);
    let window = client_of(desk, opened.pane);
    desk.state.space.map_element(window, (600, 500), false);
    desk.state.space.refresh();
    desk.state.sync_panes();
    frame(desk, 16);
    opened
}

fn client_of(desk: &Desk, pane: crate::pane::PaneId) -> Window {
    desk.state
        .panes
        .get(pane)
        .and_then(Pane::client)
        .cloned()
        .expect("a client")
}

fn frame(desk: &mut Desk, ms: u64) {
    std::thread::sleep(Duration::from_millis(ms.min(4)));
    desk.state.clock.advance(Duration::from_millis(ms));
    crate::render::frame_tick(&mut desk.state);
    let now = desk.state.clock.now();
    desk.state.settle(now);
    desk.pump();
}

/// Every frame there is, as a pass that drew it leaves it: with no GPU here
/// nothing else says one was seen.
fn drawn(desk: &mut Desk) {
    for pane in desk.state.panes.iter_mut() {
        if let Some(frame) = pane.decoration_mut() {
            frame.mark_drawn();
        }
    }
}

fn ask(desk: &mut Desk, pane: crate::pane::PaneId, style: Option<&str>) {
    desk.state.apply(crate::script::Outcome {
        commands: vec![crate::script::Command::WindowDecoration {
            id: pane.get(),
            name: style.map(ToOwned::to_owned),
        }],
        ..crate::script::Outcome::default()
    });
}

fn handing(desk: &Desk, pane: crate::pane::PaneId) -> Option<crate::handover::Handover> {
    desk.state.panes.get(pane).and_then(Pane::handover).copied()
}

/// Frames until `pane`'s new frame is in place and the change has begun, or
/// has ended, as `begun` asks.
fn until(desk: &mut Desk, pane: crate::pane::PaneId, begun: bool) {
    for _ in 0..200 {
        if handing(desk, pane).is_some() == begun {
            return;
        }
        frame(desk, 8);
    }
    panic!("the change of style never got as far as {begun}");
}

fn framed_in(desk: &Desk, pane: crate::pane::PaneId) -> Option<String> {
    desk.state
        .panes
        .get(pane)
        .and_then(Pane::decoration)
        .and_then(|frame| frame.built_style().map(ToOwned::to_owned))
}

fn client_rect(desk: &Desk, pane: crate::pane::PaneId) -> Rectangle<i32, Logical> {
    desk.state
        .real_geometry(&client_of(desk, pane))
        .expect("mapped")
}

fn configures(desk: &Desk, toplevel: &xdg_toplevel::XdgToplevel) -> usize {
    let id = wayland_client::Proxy::id(toplevel);
    desk.client
        .configures
        .iter()
        .filter(|(to, _, _)| *to == id)
        .count()
}

/// **One window is framed in a style of its own and back**: its client stays
/// where it is at the size it has, told nothing, while the frame round it
/// goes from 32 above it to 20 and 6 round it, through every step between;
/// the other window keeps the frame it had, the very same one.
#[test]
fn one_window_is_framed_in_a_style_of_its_own_and_back() {
    crate::qml::qt_test::on_the_qt_thread(|| {
        crate::qml::start().expect("Qt starts");
        let (all, own) = (style(32, 0, ""), style(20, 6, ""));
        let mut desk = Desk::new();
        let other = floating(&mut desk, &name(&all));
        let opened = floating(&mut desk, &name(&all));
        drawn(&mut desk);
        let client = client_rect(&desk, opened.pane);
        let sent = configures(&desk, &opened.toplevel);
        let untouched = desk
            .state
            .panes
            .get(other.pane)
            .and_then(Pane::decoration)
            .map(std::ptr::from_ref);

        ask(&mut desk, opened.pane, Some(&name(&own)));
        until(&mut desk, opened.pane, true);
        let mut sides = Vec::new();
        while handing(&desk, opened.pane).is_some() {
            sides.push(desk.state.insets_of(opened.pane).left);
            assert_eq!(client_rect(&desk, opened.pane), client, "{sides:?}");
            frame(&mut desk, 16);
        }
        assert!(
            sides.iter().any(|side| *side > 0 && *side < 6),
            "the frame grew through the steps between: {sides:?}"
        );
        assert!(sides.is_sorted(), "and one way: {sides:?}");
        let insets = desk.state.insets_of(opened.pane);
        assert_eq!((insets.top, insets.left), (20, 6));
        assert_eq!(framed_in(&desk, opened.pane), Some(name(&own)));
        assert_eq!(client_rect(&desk, opened.pane), client);
        let outer = desk.state.pane_outer_of(opened.pane).expect("an outer");
        assert_eq!(
            (outer.loc.x, outer.loc.y),
            (client.loc.x - 6, client.loc.y - 20)
        );
        assert_eq!(
            configures(&desk, &opened.toplevel),
            sent,
            "told nothing: its size is its own"
        );
        assert_eq!(
            desk.state
                .panes
                .get(other.pane)
                .and_then(Pane::decoration)
                .map(std::ptr::from_ref),
            untouched,
            "the other window's frame was built again"
        );

        drawn(&mut desk);
        ask(&mut desk, opened.pane, None);
        until(&mut desk, opened.pane, true);
        until(&mut desk, opened.pane, false);
        assert_eq!(framed_in(&desk, opened.pane), Some(name(&all)));
        assert_eq!(desk.state.insets_of(opened.pane).top, 32);
        assert_eq!(client_rect(&desk, opened.pane), client);
        for folder in [all, own] {
            let _ = std::fs::remove_dir_all(folder);
        }
    });
}

/// **A window bare under `pane = "none"` is framed by a style of its own**,
/// and one that asks for `none` itself is left with nothing round it.
#[test]
fn a_window_bare_under_none_is_framed_by_a_style_of_its_own() {
    crate::qml::qt_test::on_the_qt_thread(|| {
        crate::qml::start().expect("Qt starts");
        let own = style(20, 6, "");
        let mut desk = Desk::new();
        let opened = floating(&mut desk, "none");
        assert_eq!(desk.state.insets_of(opened.pane).top, 0, "the premise");
        let client = client_rect(&desk, opened.pane);
        ask(&mut desk, opened.pane, Some(&name(&own)));
        frame(&mut desk, 16);
        assert_eq!(framed_in(&desk, opened.pane), Some(name(&own)));
        assert_eq!(desk.state.insets_of(opened.pane).top, 20);
        assert_eq!(client_rect(&desk, opened.pane), client);

        drawn(&mut desk);
        ask(&mut desk, opened.pane, Some("none"));
        until(&mut desk, opened.pane, true);
        until(&mut desk, opened.pane, false);
        assert_eq!(desk.state.insets_of(opened.pane).top, 0);
        assert_eq!(client_rect(&desk, opened.pane), client);
        let _ = std::fs::remove_dir_all(own);
    });
}

/// **A tiled window's client glides to the new frame's insets and is told
/// once**: the pane stays its tile all the way, and its client is configured
/// one time, when the new frame is alone, to what that leaves of the tile.
#[test]
fn a_tiled_windows_client_glides_to_the_new_frames_insets_and_is_told_once() {
    crate::qml::qt_test::on_the_qt_thread(|| {
        crate::qml::start().expect("Qt starts");
        let (all, own) = (style(32, 0, ""), style(12, 4, ""));
        let mut desk = Desk::new();
        let opened = desk.open_surface();
        desk.state
            .decorations
            .set_style(&mut desk.state.panes, Some(name(&all)));
        desk.state
            .decorations
            .insert(&mut desk.state.panes, opened.pane, 400, 300);
        desk.arrange("tiling", "");
        // Answered, and nothing held for it any more: the window is where its
        // client and its frame put it.
        // Acknowledged too, as every real client does: one that was not is
        // taken to be still on its way to its size, and hides where its frame
        // really puts it.
        let mut acked = None;
        for _ in 0..4 {
            desk.pump();
            let (w, h) = last_configured(&desk.client, &opened.toplevel).expect("told a size");
            let role = wayland_client::Proxy::id(&opened.xdg);
            let mut told = desk.client.surface_configures.iter().rev();
            if let Some(&(_, serial)) = told.find(|(to, _)| *to == role)
                && acked != Some(serial)
            {
                opened.xdg.ack_configure(serial);
                acked = Some(serial);
            }
            commit_buffer(&desk.client, &desk.qh, &opened.surface, w, h);
            desk.pump();
            desk.state.clock.advance(Duration::from_secs(2));
            frame(&mut desk, 16);
        }
        assert!(
            crate::resizing::unanswered(&client_of(&desk, opened.pane)).is_none(),
            "the premise: the client has drawn what it was told"
        );
        drawn(&mut desk);
        let outer = desk.state.pane_outer_of(opened.pane);
        let client = client_rect(&desk, opened.pane);
        let sent = configures(&desk, &opened.toplevel);

        ask(&mut desk, opened.pane, Some(&name(&own)));
        // The layout answers within the call here. In a session it answers a
        // pass or more later, from the window manager's own process, and the
        // window has to be where it was until then: so none answers yet.
        let layout = desk.state.scripts.take();
        for _ in 0..200 {
            if handing(&desk, opened.pane).is_some() {
                break;
            }
            desk.state.clock.advance(Duration::from_millis(8));
            let now = desk.state.clock.now();
            desk.state.build_frames(now);
        }
        assert!(handing(&desk, opened.pane).is_some(), "the change begins");
        assert_eq!(desk.state.pane_outer_of(opened.pane), outer, "as it begins");
        desk.state.scripts = layout;
        let mut tops = Vec::new();
        while handing(&desk, opened.pane).is_some() {
            tops.push(desk.state.insets_of(opened.pane).top);
            assert_eq!(desk.state.pane_outer_of(opened.pane), outer, "{tops:?}");
            assert_eq!(
                configures(&desk, &opened.toplevel),
                sent,
                "told nothing on the way: {tops:?}"
            );
            frame(&mut desk, 16);
        }
        assert!(tops.iter().any(|top| *top > 12 && *top < 32), "{tops:?}");
        frame(&mut desk, 16);
        assert_eq!(configures(&desk, &opened.toplevel), sent + 1);
        assert_eq!(
            last_configured(&desk.client, &opened.toplevel),
            Some((client.size.w - 8, client.size.h + 32 - 12 - 4)),
            "what the new frame leaves of the tile"
        );
        assert_eq!(desk.state.pane_outer_of(opened.pane), outer);
        for folder in [all, own] {
            let _ = std::fs::remove_dir_all(folder);
        }
    });
}

/// **A third style waits for the change it interrupts**, which is drawn to
/// its end; and asked back to the style it is leaving, the window turns round
/// where it is, with nothing built.
#[test]
fn a_third_style_waits_for_the_change_it_interrupts() {
    crate::qml::qt_test::on_the_qt_thread(|| {
        crate::qml::start().expect("Qt starts");
        let (first, second, third) = (style(32, 0, ""), style(20, 6, ""), style(8, 8, ""));
        let mut desk = Desk::new();
        let opened = floating(&mut desk, &name(&first));
        drawn(&mut desk);
        ask(&mut desk, opened.pane, Some(&name(&second)));
        until(&mut desk, opened.pane, true);
        frame(&mut desk, 48);
        drawn(&mut desk);

        // Back: the same two frames, from where they are.
        let before = handing(&desk, opened.pane).expect("on its way");
        let now = desk.state.clock.now();
        ask(&mut desk, opened.pane, None);
        let after = handing(&desk, opened.pane).expect("turned round, not ended");
        assert_eq!(framed_in(&desk, opened.pane), Some(name(&first)));
        assert!((before.share(now) - after.share(now)).abs() < 0.02);

        // A third: the change goes on to its end, and then begins again.
        ask(&mut desk, opened.pane, Some(&name(&third)));
        frame(&mut desk, 16);
        assert_eq!(
            framed_in(&desk, opened.pane),
            Some(name(&first)),
            "cut off in the middle"
        );
        for _ in 0..200 {
            frame(&mut desk, 16);
            drawn(&mut desk);
            if framed_in(&desk, opened.pane) == Some(name(&third))
                && handing(&desk, opened.pane).is_none()
            {
                break;
            }
        }
        assert_eq!(framed_in(&desk, opened.pane), Some(name(&third)));
        assert_eq!(desk.state.insets_of(opened.pane).left, 8);
        for folder in [first, second, third] {
            let _ = std::fs::remove_dir_all(folder);
        }
    });
}

/// **No change of style is a raise** (#234): not one window's, not its way
/// back, and not every window's while one has a style of its own.
#[test]
fn a_change_of_style_leaves_the_stack_as_it_was() {
    crate::qml::qt_test::on_the_qt_thread(|| {
        crate::qml::start().expect("Qt starts");
        let (thin, thick, other) = (style(20, 2, ""), style(40, 6, ""), style(30, 4, ""));
        let mut desk = Desk::new();
        let panes: Vec<_> = (0..4)
            .map(|_| floating(&mut desk, &name(&thin)).pane)
            .collect();
        let stack = |desk: &Desk| -> Vec<Window> { desk.state.space.elements().cloned().collect() };
        let before = stack(&desk);
        assert_eq!(before.len(), 4, "the premise: four windows");
        for (at, pane) in panes.iter().enumerate() {
            for asked in [Some(name(&thick)), None] {
                drawn(&mut desk);
                ask(&mut desk, *pane, asked.as_deref());
                until(&mut desk, *pane, true);
                assert_eq!(stack(&desk), before, "window {at} begins on {asked:?}");
                until(&mut desk, *pane, false);
                assert_eq!(stack(&desk), before, "window {at} is in {asked:?}");
            }
        }
        drawn(&mut desk);
        ask(&mut desk, panes[3], Some(&name(&thick)));
        until(&mut desk, panes[3], true);
        until(&mut desk, panes[3], false);
        desk.state.apply(crate::script::Outcome {
            commands: vec![crate::script::Command::Decoration {
                name: Some(name(&other)),
            }],
            ..crate::script::Outcome::default()
        });
        for _ in 0..40 {
            frame(&mut desk, 16);
        }
        assert_eq!(
            framed_in(&desk, panes[0]),
            Some(name(&other)),
            "the premise: every other window changed"
        );
        assert_eq!(stack(&desk), before, "every window's style, and one's own");
        for dir in [thin, thick, other] {
            drop(std::fs::remove_dir_all(dir));
        }
    });
}

/// **The desktop sleeps again once the new frame is in place**: every frame
/// of the change asks for the next, and the one after it for none.
#[test]
fn the_desktop_sleeps_again_once_the_new_frame_is_in_place() {
    crate::qml::qt_test::on_the_qt_thread(|| {
        crate::qml::start().expect("Qt starts");
        let (all, own) = (style(32, 0, ""), style(20, 6, ""));
        let mut desk = Desk::new();
        let opened = floating(&mut desk, &name(&all));
        drawn(&mut desk);
        ask(&mut desk, opened.pane, Some(&name(&own)));
        until(&mut desk, opened.pane, true);
        while handing(&desk, opened.pane).is_some() {
            desk.state.redraw = false;
            frame(&mut desk, 16);
            assert!(desk.state.redraw, "the change stopped asking on its way");
        }
        for _ in 0..3 {
            frame(&mut desk, 16);
        }
        desk.state.redraw = false;
        frame(&mut desk, 16);
        assert!(!desk.state.redraw, "a change that has ended goes on asking");
        for folder in [all, own] {
            let _ = std::fs::remove_dir_all(folder);
        }
    });
}

/// **A window changing style draws both frames and never neither**: from the
/// pass the new one is in place to the last, the two are there and one of
/// them is whole, and before it the old one is alone.
#[test]
fn a_window_changing_style_draws_both_frames_and_never_neither() {
    crate::qml::qt_test::on_the_qt_thread(|| {
        crate::qml::start().expect("Qt starts");
        let (all, own) = (style(32, 0, ""), style(20, 6, ""));
        let mut desk = Desk::new();
        let opened = floating(&mut desk, &name(&all));
        drawn(&mut desk);
        ask(&mut desk, opened.pane, Some(&name(&own)));
        let mut both = 0;
        for _ in 0..200 {
            let now = desk.state.clock.now();
            let frames = desk
                .state
                .panes
                .get_mut(opened.pane)
                .and_then(Pane::frames_mut)
                .expect("a window with no frame at all on the way");
            match frames.leaving {
                Some((leaving, handover)) => {
                    both += 1;
                    let (own_alpha, leaving_alpha) = handover.opacities(now);
                    assert!(own_alpha.max(leaving_alpha) >= 1.0);
                    assert_eq!(leaving.built_style(), Some(name(&all).as_str()));
                }
                None if frames.decoration.built_style() == Some(name(&own).as_str()) => break,
                None => assert_eq!(both, 0, "the old frame came back"),
            }
            frame(&mut desk, 16);
        }
        assert!(both > 3, "drawn together for {both} frames");
        for folder in [all, own] {
            let _ = std::fs::remove_dir_all(folder);
        }
    });
}

/// **A style's slot goes out with its frame**: a rule of the old style's is
/// still shown, fading, for as long as the two are drawn, and is let go of
/// with the last of it; the other style's comes with the new frame.
#[test]
fn a_styles_slot_goes_out_with_its_frame() {
    crate::qml::qt_test::on_the_qt_thread(|| {
        crate::qml::start().expect("Qt starts");
        let rule =
            "[[rules]]\nmatch = \"*\"\npart = \"pane\"\nslot = \"behind\"\neffect = \"ring\"\n";
        let place = crate::effect::host::tests::scratch("styles-slot");
        crate::effect::host::tests::folder(
            &place,
            "ring",
            "api = 2\ninputs = [\"shape\"]\nfrag = \"effect.frag\"\n",
            &[(
                "effect.frag",
                "vec4 sol_effect(vec2 uv) { return vec4(sol_shape(uv)); }\n",
            )],
        );
        let (all, own) = (style(32, 0, rule), style(20, 6, ""));
        let mut desk = Desk::new();
        desk.state.effects = crate::effect::host::Host::new(crate::effect::host::Library::with(
            Some(place.clone()),
            place.join("none"),
        ));
        let opened = floating(&mut desk, &name(&all));
        desk.state.apply_style_rules();
        drawn(&mut desk);
        let owner = Owner::Pane(opened.pane, PaneSlot::Pane);
        let wanted = |desk: &mut Desk| {
            let slots = crate::render::build_slots(&mut desk.state);
            (
                slots.wanted(&owner, Slot::Behind),
                slots.opacity(&owner, Slot::Behind),
            )
        };
        assert_eq!(
            wanted(&mut desk),
            (true, 1.0),
            "the premise: its rule holds"
        );
        // What a run leaves, which is what a fade is from.
        let key = crate::render::build_slots(&mut desk.state)
            .key(&owner, Slot::Behind)
            .expect("a rule");
        let _ = desk.state.store.slot_mut(&owner, Slot::Behind, key);

        ask(&mut desk, opened.pane, Some(&name(&own)));
        until(&mut desk, opened.pane, true);
        let mut opacities = Vec::new();
        while handing(&desk, opened.pane).is_some() {
            let (held, opacity) = wanted(&mut desk);
            if held {
                opacities.push(opacity);
            }
            frame(&mut desk, 16);
        }
        assert!(
            opacities.len() > 3 && opacities.windows(2).all(|pair| pair[1] <= pair[0]),
            "it went out through the steps between: {opacities:?}"
        );
        assert!(!wanted(&mut desk).0, "and is gone with its frame");
        for folder in [all, own, place] {
            let _ = std::fs::remove_dir_all(folder);
        }
    });
}

/// **Every window's style changing to the one a window is leaving turns that
/// window round** (#234): it is on its way from its own style to the common
/// one as the common one becomes its own, and both frames are kept, so it goes
/// back from where it is rather than having the two change places at once.
#[test]
fn every_windows_style_changing_back_turns_one_on_its_way_round() {
    crate::qml::qt_test::on_the_qt_thread(|| {
        crate::qml::start().expect("Qt starts");
        let (all, own) = (style(32, 0, ""), style(20, 6, ""));
        let mut desk = Desk::new();
        let opened = floating(&mut desk, &name(&all));
        for asked in [Some(name(&own)), None] {
            drawn(&mut desk);
            ask(&mut desk, opened.pane, asked.as_deref());
            until(&mut desk, opened.pane, true);
            if asked.is_some() {
                until(&mut desk, opened.pane, false);
            }
        }
        frame(&mut desk, 48);
        drawn(&mut desk);
        let of = |desk: &Desk, style: &std::path::Path| {
            let now = desk.state.clock.now();
            let (is, leaving) = handing(desk, opened.pane)
                .expect("on its way")
                .opacities(now);
            if framed_in(desk, opened.pane) == Some(name(style)) {
                is
            } else {
                leaving
            }
        };
        let before = (of(&desk, &all), of(&desk, &own));
        let insets = desk.state.insets_of(opened.pane);
        assert!(before.0 < 1.0 || before.1 < 1.0, "the premise: part way");
        desk.state.apply(crate::script::Outcome {
            commands: vec![crate::script::Command::Decoration {
                name: Some(name(&own)),
            }],
            ..crate::script::Outcome::default()
        });
        assert_eq!(framed_in(&desk, opened.pane), Some(name(&own)));
        let after = (of(&desk, &all), of(&desk, &own));
        assert!(
            (before.0 - after.0).abs() < 0.05 && (before.1 - after.1).abs() < 0.05,
            "the frames changed places at once: {before:?}, {after:?}"
        );
        let then = desk.state.insets_of(opened.pane);
        assert!((insets.top - then.top).abs() <= 1, "{insets:?}, {then:?}");
        until(&mut desk, opened.pane, false);
        assert_eq!(desk.state.insets_of(opened.pane).left, 6);
        for folder in [all, own] {
            let _ = std::fs::remove_dir_all(folder);
        }
    });
}

/// **A window that changes style while it glides arrives where it is**
/// (#234, and #438 for a frame that grows): a window let out of its tile and
/// given another style with it is on both at once, and a glide still aimed at
/// the rectangle its old frame gave it would end in a jump to the new one's.
#[test]
fn a_window_that_changes_style_while_it_glides_is_aimed_where_it_will_be() {
    crate::qml::qt_test::on_the_qt_thread(|| {
        crate::qml::start().expect("Qt starts");
        let (all, own) = (style(32, 0, ""), style(20, 6, ""));
        let mut desk = Desk::new();
        let opened = floating(&mut desk, &name(&all));
        drawn(&mut desk);
        ask(&mut desk, opened.pane, Some(&name(&own)));
        until(&mut desk, opened.pane, true);
        let outer = desk.state.pane_outer_of(opened.pane).expect("outer");
        let away = Rectangle::new((outer.loc.x + 200, outer.loc.y + 100).into(), outer.size);
        let now = desk.state.clock.now();
        desk.state.place(
            opened.pane.get(),
            crate::state::snapshot::to_rect(away),
            crate::script::AnimationSpec {
                duration: Duration::from_millis(900),
                ..crate::script::AnimationSpec::default()
            },
            now,
            crate::state::placement::Standing::Free,
        );
        until(&mut desk, opened.pane, false);
        let aimed = desk
            .state
            .panes
            .get(opened.pane)
            .and_then(crate::present::course)
            .map(|(_, to)| to)
            .expect("the premise: it is still gliding");
        let arrives = desk.state.pane_outer_of(opened.pane).expect("outer");
        assert_eq!(aimed, arrives.to_f64(), "it would jump as it arrived");
        for folder in [all, own] {
            let _ = std::fs::remove_dir_all(folder);
        }
    });
}
