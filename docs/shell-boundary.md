# Shell hosting and integration

Solium manages windows and provides primitives for desktop UI. A shell supplies
bars, docks, launchers and other scenes as configuration. It can live in this
repository or be a separate project; it does not require a separate desktop
environment.

A shell is hosted in the compositor's QML engine, beside the window frames:
name its root with `shell = { scene = "<path to QML>" }`. The default
configuration (`crates/solium/default-config`, copied into
`~/.config/solium` on install) hosts its own taskbar and shell this way.

There are two integration paths:

| Path | What it gets |
|---|---|
| Hosted QML | `import Solium`, live models, shared theme, compositor clock, `sol.surface`, explicit input and work-area reservation |
| Separate client | Ordinary Wayland and layer-shell behavior; no access to the in-process QML engine or its models |

Quickshell-specific in-process compatibility was removed. A Quickshell panel
can still run separately as a layer-shell client. External shells face the
missing management protocols listed in [known limitations](gaps.md).

Use this guide by task:

- [Host your own shell](#hosting-a-shell).
- [Read models, handle input and issue commands](#what-a-hosted-shell-is-given).
- [Provide a pointer scene](#what-a-pointer-scene-is-given).
- [Understand boundaries](#what-it-is-not-given) and [costs](#what-hosting-costs-honestly).
- [Start portals, authentication agents and other session services](#how-the-rest-of-the-desktop-starts).

The architecture discussion below distinguishes implemented hosting from
planned cross-scene animation. Sharing an engine does not itself provide
flights, morphs or live icon anchors.

## The requirement that decides the architecture

> An object should be able to move from the dock into a window's titlebar.

Not "look similar in both". *Move* — one object, travelling, unbroken.

That single requirement rules out the conventional answer. If the shell is a
separate process painting its own pixels, then a dock icon and a titlebar are
two scene graphs in two processes with two stylesheets, and an object cannot
cross between them; the best available is a fake — dissolve one, appear in the
other — which is exactly the kind of thing this project exists not to build.

The same requirement, in a weaker form, rules it out again: "the shell changes
colour, so the decorations change too" is trivial when there is one theme
object, and a synchronisation problem forever when there are two.

## So: one engine

The compositor hosts **one QML engine**. Window decorations are scenes in it,
and so is a hosted shell's bar, dock and launcher. A scene that imports
`Solium` gets the same `Solium.Theme` singleton the frames read, because there
is only one of it.

That gives, in order of how hard they would otherwise be:

- **One design system.** `Solium.Theme`
  (`crates/solium/qml/Solium/Theme.qml`) is what the window frames and the
  loading window are drawn with, and any hosted scene that imports `Solium`
  can read it. Changing a colour there changes the titlebars and a shell that
  uses it together, with no rebuild, because they read the same object and
  not two copies. A shell brought in with a theme of its own keeps its own
  until it is pointed at this one. Two of the compositor's own scenes keep
  fixed colours instead: the fallback pointer, which has to stay legible over
  whatever a client drew, and the default wallpaper.
- **Objects that travel, planned.** The aim is that an item can leave the
  dock and land in a titlebar, one object the whole way. None of it is built,
  and it will not be a reparent: every scene has a `QQuickWindow` of its own,
  so each is its own scene graph, and an item cannot move from one to
  another. The plan is a flight or a morph: a third, live instance of the same
  component, drawn over both ends while they are hidden and moved on the
  compositor's clock. One engine is what lets that instance be the component
  itself, with the same theme, rather than a picture of it.
- **No protocol for shell geometry, planned.** A hosted dock's icon
  rectangles need not be published to the compositor, because the
  compositor's engine already has them. The plan is for a scene to name an
  item as an anchor (`Solium.region`) and for an animation to aim at that
  name, read again on every frame, so a genie follows an icon while it moves
  and can never animate against a stale copy. Nothing of that is built yet;
  it is tracked under Later in
  [#169](https://github.com/Lilium-Linux/solium/issues/169). Today a genie
  aims at a window, a `sol.surface` scene or a fixed rectangle
  ([modes.md](modes.md)). Only a dock that runs as its own program would need
  a protocol to hand its rectangles over.

This is the arrangement Apple has, and it is unavailable to anyone configuring
an existing compositor. It is the reason for writing one.

## Hosting a shell

### Naming it

In `~/.config/solium/user.lua` (or your own `config.lua`):

```lua
return {
    shell = { scene = "~/.config/solium/shell/shell.qml" },
}
```

`~` is expanded. The scene is drawn on every monitor, one instance each, over
the windows and across the whole monitor; each instance reads its own monitor
as `Solium.monitor`. `shell = { on = "primary" }`, or a connector name, draws
one instance instead
(`script::tests::the_shell_is_on_every_monitor_unless_the_configuration_names_one`).
It takes the pointer only where its items take input, as "Clickable only
where it takes input" under
[What a hosted shell is given](#what-a-hosted-shell-is-given) says; everywhere
else the pointer goes to the windows under it. `super+shift+r` picks up
a change to the setting, and tries again a scene that would not load, so a
typo in the shell costs a reload rather than the session
(`state::tests::real_client::a_reload_tries_again_a_scene_that_would_not_load`).
Editing a file under the scene's own directory
rebuilds the scene with no reload at all: that is checked every half second
while frames are being drawn.
Leaving `shell.scene` unset or false hosts no shell; reloading then removes
one that was hosted.

A reload does not rebuild a hosted scene. `sol.surface` declared again with the
same scene file writes the properties that changed into the live scene, so an
open popup, a running animation or a half-typed query survives
`super+shift+r`; only a different scene file builds the scene again
(`scripted::tests::a_redeclared_property_is_written_into_the_live_scene`).

`SOLIUM_SHELL_SCENE=<file>` overrides the setting for one run. It is how
`dev/run-shell.sh` hosts a shell under development without touching the
configuration you normally run; see `dev/README.md`.

### Installing one next to your configuration

A shell is its own repository. Clone it beside your configuration and name its
root file:

```sh
git clone <the shell's repository> ~/.config/solium/shell
```

```lua
shell = { scene = "~/.config/solium/shell/shell.qml" },
```

A shell that imports its own files by relative path needs nothing more.

`solium --check-qml <file>` loads one file without starting a compositor and
prints `ok` or what Qt reported, which is the quick way through a chain of
"type X unavailable" errors. It exits with 1 when the file does not load.

## What a hosted shell is given

**A canvas.** One scene per monitor, each the size of its whole monitor, on
the `top` layer: over the windows, under a layer-shell client's own `top` layer
surfaces, and covered by a fullscreen window unless `fullscreen.covers` says
otherwise
(`scripted::tests::a_surface_on_every_monitor_has_one_live_scene_per_monitor`).
It gets pointer motion, every mouse button as itself, the wheel, and the
modifiers held, so a `MouseArea` or a `WheelHandler` works as it does anywhere
(`qml::hosted::tests::a_right_press_reaches_a_mouse_area_as_the_right_button`,
`qml::hosted::tests::the_wheel_reaches_a_wheel_handler_with_its_angle`).
Each event carries its time, so a double press is a double-click and a
`TapHandler` counts its taps, by Qt's own double-click interval and distance
(`qml::hosted::tests::a_double_press_on_a_mouse_area_is_one_double_click`,
`qml::hosted::tests::a_tap_handler_counts_taps_by_when_they_happened`,
`qml::hosted::tests::two_presses_further_apart_than_the_interval_are_two_single_clicks`).
The wheel with `super` held stays the compositor's
(`state::tests::real_client::reflow_on_close::hosted::super_and_the_wheel_stay_the_compositors_over_a_scene`),
and while the session is locked none of it reaches the scene
(`state::tests::real_client::lock_focus::the_wheel_over_a_hosted_scene_is_not_the_scenes_while_locked`,
`state::tests::real_client::lock_focus::a_button_let_go_behind_the_lock_is_not_held_after_it`).
A press the scene held when the session locked is cancelled, not clicked: a
`MouseArea`, a `Button` or a `TapHandler` holding it hears `canceled`
(`state::tests::real_client::lock_focus::the_lock_lets_go_of_a_hosted_scenes_press_and_its_hover`,
`qml::hosted::tests::a_press_let_go_of_unseen_is_cancelled_not_clicked`).
A monitor that arrives gets its instance there and then, and one that goes
takes its instance with it
(`scripted::tests::an_instance_goes_with_its_monitor_and_comes_with_a_new_one`).
It reads where it is from `Solium.monitor`, below; `screenInfo` is gone.

**Clickable only where it takes input.** The compositor asks the live item
tree under the pointer, so a point is the scene's only where a visible,
enabled item that is not fully transparent takes input: any item that accepts
mouse buttons — a `MouseArea`, a Qt Quick Controls control such as a `Button`
or a `TextField`, a `TextInput` or `TextEdit`, a `Flickable` (a `ListView`
among them), a `PathView`, a `MultiPointTouchArea` — a pointer handler other
than `HoverHandler`, such as a `TapHandler` or a `DragHandler`, a link in a
`Text` with an `onLinkActivated` handler, or an item marked
`Solium.input: true`.
An item at opacity 0, itself or through an ancestor, takes nothing, though Qt
would still deliver to it
(`qml::hosted::tests::the_item_tree_decides_what_a_point_claims`). The rest of
a `Text` takes no press, nor does a link nothing handles, and a plain
label takes nothing at all
(`qml::hosted::tests::a_text_takes_a_press_only_on_a_link`).
`Solium.input: "hover"` takes the pointer's motion and
leaves presses to what is under it, which is how an edge strip reveals a
hidden dock. A `HoverHandler` on an item that takes no press itself takes only
the motion in the same way, and a press there goes to what is under it.
`Solium.input: false` takes an item out. An item's shape counts,
through its `containmentMask`, so a rounded popup's corners pass clicks
through; a mask written in QML has to be typed,
`function contains(point: point): bool`, or Qt ignores it, and it answers for
the whole item, its bounds too. A disabled handler takes nothing
(`qml::hosted::tests::a_disabled_handler_claims_nothing`), and neither does a
`MouseArea` with `enabled: false`, though its `enabled` is its own rather than
the item's, so what is in it and a pointer handler on it still take their own
(`qml::hosted::tests::a_disabled_mouse_area_claims_nothing_of_its_own`): a
full-screen background `MouseArea` that is switched off leaves a touch and a
click to what is under its scene
(`state::tests::real_client::reflow_on_close::hosted::a_disabled_mouse_area_over_a_scene_leaves_its_touch_and_its_click_to_the_scene_under_it`,
`state::tests::real_client::reflow_on_close::hosted::a_mouse_area_enabled_again_over_a_scene_takes_its_touch_and_its_click_again`).
An open Qt Quick Controls popup, a `Popup`, a `Menu` or a `ComboBox`'s list, takes the
points it is drawn on, though Qt draws it in the window's overlay rather than
under the scene's root
(`qml::hosted::tests::an_open_controls_popup_claims_its_press`), and
`Solium.input` written on the `Popup` is that item's
(`qml::hosted::tests::solium_input_on_a_controls_popup_is_its_items`). A
popup is laid out against the whole scene, so a `Menu` opens where it is
asked to
(`qml::hosted::tests::a_controls_popup_is_laid_out_against_the_whole_scene`),
and a modal one takes every point of its scene while it is open, as Qt's own
modality does
(`qml::hosted::tests::a_modal_popup_takes_every_point_of_its_scene_while_it_is_open`).
Everywhere else the window under the shell gets the press and the wheel
(`state::tests::real_client::reflow_on_close::hosted::the_wheel_where_the_shell_draws_nothing_is_the_windows_under_it`),
and where the scene takes a press, the window under it does not have the
pointer, nor the keyboard when focus follows the mouse. A press the scene
took is its until every button is up, wherever the pointer goes meanwhile,
and the pointer keeps the shape it had at the press
(`state::tests::real_client::reflow_on_close::hosted::a_press_where_the_shell_draws_nothing_reaches_the_window_under_it`,
`state::tests::real_client::reflow_on_close::hosted::a_release_after_dragging_off_a_shell_button_reaches_the_scene`,
`state::tests::real_client::reflow_on_close::hosted::a_press_a_scene_holds_keeps_its_shape_over_a_resize_border`,
`state::tests::real_client::reflow_on_close::hosted::focus_follows_the_mouse_through_a_shell_only_where_it_takes_no_press`,
`qml::hosted::tests::the_item_tree_decides_what_a_point_claims`).

**Popups that hold the pointer.** `Grab { name: "tray-menu"; target: menu;
active: menu.visible; onDismissed: menu.close() }` holds the pointer for the
scene while it is active
(`qml::hosted::tests::a_grab_is_held_while_active_and_dismissed_on_request`):
motion and the wheel go to it wherever the pointer is, and no window has the
pointer, nor its frame, nor the keyboard when focus follows the mouse
(`state::tests::real_client::reflow_on_close::hosted::while_a_grab_is_held_the_pointer_is_the_scenes`,
`state::tests::real_client::reflow_on_close::hosted::while_a_grab_is_held_the_wheel_is_the_scenes`,
`state::tests::real_client::reflow_on_close::hosted::while_a_grab_is_held_no_window_takes_focus_frame_or_cursor_from_the_pointer`).
Its `target` is an item or a Qt Quick Controls `Popup`, a `Menu` among them;
anything else has no points, so every press dismisses the grab, and the log
says so
(`qml::hosted::tests::a_controls_popup_is_a_grabs_target`).
A press inside its target is the scene's, even where no item there takes
input
(`state::tests::real_client::reflow_on_close::hosted::a_press_inside_the_grab_target_reaches_the_scene`).
With more than one `Grab` of a scene active, a press inside any of their
targets is the scene's, and the newest one's `name` is the one `outside_click`
is looked up by
(`qml::hosted::tests::a_scenes_newest_grab_is_reported_and_every_active_one_counts`).
A press outside it dismisses it: every active `Grab` of the scene hears
`dismissed`, newest first
(`qml::hosted::tests::a_scenes_newest_grab_is_reported_and_every_active_one_counts`),
and the press is then swallowed, its release with it, or passed on to
whatever is under it when `outside_click` says `"pass"`
(`state::tests::real_client::reflow_on_close::hosted::a_press_outside_a_grab_dismisses_it_and_is_swallowed_by_default`,
`state::tests::real_client::reflow_on_close::hosted::with_outside_click_pass_the_dismissing_press_reaches_the_window_under_it`).
However a grab ends, swallowed, passed, or let go of by its scene, the window
under the pointer has the pointer back at once, or, when the scene holds a
press as it ends, at that press's release, so a click there with no motion
before it reaches it
(`state::tests::real_client::reflow_on_close::hosted::a_swallowed_outside_press_gives_the_pointer_back_to_the_window_under_it`,
`state::tests::real_client::reflow_on_close::hosted::a_popup_that_closes_by_itself_gives_the_pointer_back_to_the_window_under_it`,
`state::tests::real_client::reflow_on_close::hosted::a_surface_taken_away_gives_the_pointer_back_to_the_window_under_it`,
`state::tests::real_client::reflow_on_close::hosted::a_popup_closed_during_a_press_inside_it_gives_the_pointer_back_at_the_release`).
`shell.outside_click` in `config.lua` is the hosted shell's, `"swallow"` by
default, and a table names grabs, `{ default = "swallow", ["tray-menu"] =
"pass" }`
(`script::tests::the_shell_takes_its_outside_click_from_the_configuration`,
`state::tests::real_client::reflow_on_close::hosted::a_policy_named_for_the_grab_beats_the_default`).
Any other value, in the word or in the table, fails the configuration's load
(`script::tests::an_unknown_outside_click_is_refused`).
One grab is held at a time, and one another scene takes dismisses it
(`state::tests::real_client::reflow_on_close::hosted::a_grab_another_scene_takes_dismisses_the_one_held`).
A surface the pointer does not reach, declared `interactive = false`, holds
no grab, and its scene's grabs dismiss none
(`state::tests::real_client::reflow_on_close::hosted::a_surface_the_pointer_does_not_reach_holds_no_grab`);
one declared so while it holds a grab hears it dismissed
(`state::tests::real_client::reflow_on_close::hosted::a_surface_declared_again_out_of_the_pointers_reach_dismisses_the_grab_it_held`).
A press the scene already held when its grab began keeps the pointer until
its release, so a button whose press opens a menu is let go of as usual
(`state::tests::real_client::reflow_on_close::hosted::a_press_held_when_a_grab_begins_keeps_the_pointer_until_its_release`).
A game's pointer lock is let go while a grab is held, at once even while a
press of the game's own still keeps the pointer on it, and comes back after it
(`state::tests::real_client::reflow_on_close::hosted::a_grab_suspends_a_pointer_lock_and_the_lock_comes_back_after`,
`state::tests::real_client::reflow_on_close::hosted::a_grab_begun_during_a_press_on_a_locked_window_lets_go_of_the_lock_at_once`),
and locking the session dismisses it
(`state::tests::real_client::reflow_on_close::hosted::locking_the_session_dismisses_a_hosted_grab`).
No grab is held behind the lock; one a scene takes there is held once the
lock is gone
(`state::tests::real_client::lock_focus::a_grab_a_scene_takes_behind_the_lock_is_held_once_it_is_gone`).

**The keyboard, when an item asks.** `TextField { Solium.keyboard.wants:
activeFocus; Solium.keyboard.claims: [ "Escape", "Return", "Up", "Down" ] }`
takes the keyboard while it is visible and wants it
(`qml::hosted::tests::a_field_that_wants_the_keyboard_reports_its_claims`,
`qml::hosted::tests::an_invisible_field_does_not_hold_the_keyboard`). When
more than one visible item of a scene wants it, the one with active focus
holds it, else the one that came to want it last, and only that item's
`claims` count
(`qml::hosted::tests::the_holder_is_the_focused_wanting_item_else_the_one_that_wanted_last`).
Every hosted scene's window is active from the start, so `focus: true` gives a
field `activeFocus`; bind `wants` to it, because the compositor takes the
keyboard back by taking that focus away. Whatever `wants` is bound to, a
scene the keyboard was taken back from does not take it again until an item
asks anew: it comes to want it, is shown again, or takes active focus again
(`qml::hosted::tests::a_scene_let_go_of_takes_the_keyboard_again_only_when_asked_anew`).
Written on a container around the field, `wants` works too: the field inside
loses its focus when the keyboard is taken back, and taking it again asks
anew for the container
(`qml::hosted::tests::a_let_go_takes_the_focus_from_a_field_inside_the_container_that_wants_the_keyboard`).
Written on a Qt Quick Controls
`Popup`, which is no item, `Solium.keyboard` is the popup's own, its
`activeFocus` and its being open, so a search popup is `Popup { focus: true;
Solium.keyboard.wants: activeFocus; TextField { focus: true } }`
(`qml::hosted::tests::a_field_in_a_popup_that_wants_the_keyboard_takes_the_keys`);
on anything that is neither an item nor a `Popup` it holds nothing, and the
log says so. Such a popup holds the pointer with a `Grab` and the keyboard at
once: a press outside it dismisses it and the window under the pointer has
the pointer back, and the keyboard once the field lets go
(`state::tests::real_client::reflow_on_close::hosted::a_search_popup_holding_the_pointer_and_the_keyboard_gives_both_back_when_dismissed`). The
window that had the keyboard loses it meanwhile, still reads as the focused
window and is drawn focused, and gets it back when the field lets go
(`state::tests::real_client::reflow_on_close::hosted::the_window_gets_the_keyboard_back_when_the_shell_lets_go`).
Text comes from the compositor's own keyboard state, so typing works with any
layout active, Russian included
(`input::tests::russian_typed_through_the_compositor_reaches_a_hosted_text_field`,
`input::tests::while_the_shell_holds_the_keyboard_russian_letters_reach_it_as_cyrillic`),
and with Control held a letter is named by the one your Latin layout has on
that key, as Qt names it, so `ctrl+a` and `ctrl+z` work with Russian active
(`input::tests::ctrl_a_selects_all_in_a_hosted_text_field_on_russian`),
and a key held repeats at the keyboard's own rate
(`input::tests::a_held_key_repeats_into_the_scene_at_the_keyboards_rate`,
`input::tests::a_held_key_noticed_late_still_repeats_at_the_keyboards_rate`),
unless your keymap says it does not, as it says of a modifier, AltGr among
them, and of a group toggle such as `grp:alt_shift_toggle`
(`input::tests::a_held_modifier_does_not_repeat_into_the_scene`,
`input::tests::a_held_group_toggle_does_not_repeat_into_the_scene`). A group
toggle never repeats, even on a key that does, as `grp:alt_space_toggle`'s
is
(`input::tests::a_held_group_toggle_on_space_does_not_repeat_into_the_scene`).
The compositor's bindings keep working, `super+q` on Russian among them,
except the keys the item claims, which are the field's
(`input::tests::an_unclaimed_super_binding_still_fires_on_russian_while_the_shell_holds_the_keyboard`,
`input::tests::a_claimed_key_reaches_the_scene_and_not_its_binding`); a claim
is spelled as `sol.bind` spells a key. `shell.keyboard.bindings` in
`config.lua` is `"except_claimed"` by default, which is that: every binding
but the claimed keys. `"all"` keeps every binding, claimed or not, and
`"none"` gives the shell every key
(`input::tests::with_bindings_all_a_claimed_binding_wins`,
`input::tests::with_bindings_none_even_super_bindings_reach_the_scene`,
`script::tests::the_shell_takes_its_keyboard_bindings_from_the_configuration`).
Any other value fails the load too
(`script::tests::an_unknown_keyboard_bindings_is_refused`),
and a reload that changes it applies from the next key, while the shell holds
the keyboard
(`state::tests::real_client::reflow_on_close::hosted::a_bindings_policy_redeclared_while_the_shell_holds_the_keyboard_applies_at_once`).
The Ctrl+Alt escapes always work
(`input::tests::the_escape_hatches_beat_a_shell_that_holds_the_keyboard`).
Clicking a window or `sol.focus` takes the keyboard back
(`state::tests::real_client::reflow_on_close::hosted::clicking_a_window_ends_the_shells_hold`,
`state::tests::real_client::reflow_on_close::hosted::sol_focus_ends_the_shells_hold`),
and so does locking the session; no scene holds it behind the lock, and one
that asks there has it once the lock is gone
(`state::tests::real_client::lock_focus::no_scene_holds_the_keyboard_while_the_session_is_locked`).
The pointer crossing a window does not take it back, even with focus
following the mouse
(`state::tests::real_client::reflow_on_close::hosted::the_pointer_crossing_a_window_does_not_end_the_shells_hold`).
One scene holds it at a time
(`state::tests::real_client::reflow_on_close::hosted::a_hold_another_scene_takes_returns_to_the_window_the_first_took_it_from`),
and a scene whose monitor is unplugged gives it back
(`state::tests::real_client::reflow_on_close::hosted::a_monitor_unplugged_while_its_scene_holds_the_keyboard_gives_it_back`).
A surface the pointer does not reach, declared `interactive = false`, holds
no keyboard, as it holds no grab, since nothing could click it to take the
keyboard back; one declared so while its scene holds it gives it back
(`state::tests::real_client::reflow_on_close::hosted::a_surface_the_pointer_does_not_reach_holds_no_keyboard`,
`state::tests::real_client::reflow_on_close::hosted::a_surface_declared_again_out_of_the_pointers_reach_gives_the_keyboard_back`).
The compositor's own Qt loads no input method from your session, so IBus and
the like do not run inside it
(`launch::tests::the_compositors_qt_takes_no_input_method_from_the_session`);
the programs it starts still get yours
(`launch::tests::a_spawned_program_gets_the_input_method_the_compositors_qt_does_not`).

**The compositor's clock and frames.** Its animations advance on the same
clock as every window transform, a running animation asks for the next frame,
and the scene is redrawn only when Qt says it changed. Qt is served between
frames too: a `Timer` fires on time on an idle desktop, and what Qt waits on a
descriptor for — a socket, an answer from another thread — arrives when it
is ready, with no frame drawn unless the scene changed. A `Timer` is on that
same clock, so one beside an animation nothing draws still fires.

**The `Solium` QML module.** `Theme` above all: the colours, fonts and
metrics the frames are drawn with. Everything `import Solium` brings is
written unqualified, as `Theme` is: the singletons `Theme`, `Keyboard`
("The keyboard, live", below) and `Monitors` ("Its monitor, live", below);
the models `Windows` ("Windows, live", below), `Workspaces` ("Workspaces, as
the configuration has them", below), `Apps` and `Folder`, which every scene
reads by name, but which are no singletons: Solium's own lock scenes and
the pointer's scene, the scenes drawn over the lock, read empty ones under
the same names, a `Tray` with no items and a `Media` with no players, and a
`Network`, a `Bluetooth` and a `Session` that name nothing ("The machine's
own services, live", below)
(`lock_auth::tests::a_lock_scene_reads_only_what_a_lock_may_show`,
`lock_auth::tests::the_pointer_scene_reads_only_what_a_lock_may_show`); the types `Grab` ("Popups that hold the
pointer", above), `WindowList` ("Windows, live") and `WorkspaceList`
("Workspaces, as the configuration has them"); the pane-style types
`PaneStyle` and `Layer`, `Thumbnail` ([below](#thumbnails)), `Popout` ([below](#popouts)), and the keyboard
pill's `KeyboardPill` and `KeyboardPillLayer` (the [panes README](../crates/solium/qml/panes/README.md)); and the attached
`Solium` object, which any item can read, with exactly seventeen members:
`Solium.monitor`, the monitor this instance of the scene is on (below);
`Solium.input`, `true`, `false` or `"hover"` (above);
`Solium.surface.reserve.top`, `right`, `bottom` and `left` ("Room of its own",
below); `Solium.keyboard.wants` and `claims` (above); `Solium.status`,
the text `sol.status` set ("Workspaces, as the configuration has them",
below); `Solium.groups`, each group's pose this frame, by its name
([below](#a-world-the-window-manager-moves)); `Solium.send(action, data)`,
what it asks Lua to do
([below](#what-a-hosted-shell-is-given)); `Solium.cursor`, the pointer, and
the hotspot a pointer scene sets
([What a pointer scene is given](#what-a-pointer-scene-is-given));
`Solium.drag`, what an application is dragging
([What a drag's scene is given](#what-a-drags-scene-is-given));
`Solium.startDrag(data, callback)`, a drag out of the scene
([Fingers, files and the clipboard](#exchange));
`Solium.data` and `Solium.request(action, data, callback)`, what the
configuration tells a scene and answers it
("[Data of your own](#data)", below);
`Solium.region`, `Solium.radius`, `Solium.smoothing`, `Solium.material` and
`Solium.materialState`, an effect drawn behind an item
("[Materials](#materials)", below);
and `Solium.morph`, an item that becomes an item of another scene
([below](#morphs))
(`qml::hosted::tests::the_attached_type_shares_the_solium_uri_with_the_shipped_module`).
Nothing else is public: `Insets`, `ClientTreatment` and `ClientShadow` are
internal, and the row types have no name, so a shell's own `Monitor.qml` is
not shadowed
(`qml::hosted::tests::a_shell_file_named_like_a_row_is_still_the_shells`),
and `Window` is still Qt Quick's in a scene that imports both
(`qml::hosted::tests::a_quick_window_is_still_qt_quicks_beside_the_windows_model`),
and a shell's own `Workspace.qml` is its own
(`qml::hosted::tests::a_shell_file_named_like_a_workspace_is_still_the_shells`).
A shell's own file named like a type or singleton the compositor registers
(`Grab`, `Keyboard`, `Monitors`) is hidden by it: a `Monitors.qml` beside a
scene is the `Monitors` model there, and a scene that creates one does not
build, so name such a file otherwise
(`qml::hosted::tests::a_shell_file_named_like_a_singleton_is_hidden_by_it`).
It is the other way round for the models that are no singletons: a
`Windows.qml` beside a scene hides the `Windows` model in it, so name that
otherwise too.
A `Theme.qml` of your own in `~/.config/solium/qml/Solium/` is meant to
override the shipped one, and does not yet: the shipped module is found first
([#88](https://github.com/Lilium-Linux/solium/issues/88)).
The attached `Solium` object and `Grab` belong to a hosted scene, which
`sol.surface` builds on a monitor. A pane's layers are hosted on no monitor:
`Solium.send` reaches `sol.on("frame")` and a `Grab` holds the pointer and the
keys for the frame (the panes README, "Sending to Lua, and a panel over the
window"), and the rest is as below. Elsewhere (the loading window, the
pointer's scene, the fallback pointer) they build and do nothing:
`Solium.monitor` is an
absent row with an empty `name` and `present: false`, `Solium.surface.reserve`
reserves nothing, and `Solium.keyboard` and a `Grab` hold nothing
(`qml::hosted::tests::a_scene_hosted_on_no_monitor_reads_an_absent_monitor`,
`qml::hosted::tests::an_unhosted_scene_may_bind_a_reserve_and_reserves_nothing`,
`qml::hosted::tests::an_unhosted_scene_may_bind_the_keyboard_and_holds_nothing`).
`Solium.input` changes nothing there either, since what reaches a pane's
layers is decided by the pane, not by the scene's item tree. `Theme` and
`Keyboard` are the same in every scene.

<a id="exchange"></a>
### Fingers, files and the clipboard

What Qt Quick does with input it does here, with nothing to set up:

- **An item outside its parent's bounds** hears the pointer: a menu that is a
  child of the button that opens it, drawn above the bar's row, is pressed
  and hovered where it is drawn. An ancestor that clips ends it, as in Qt, and
  so does the edge of the surface itself
  (`qml::exchange::tests::a_child_outside_its_parents_bounds_hears_presses_and_hover`).
- **Fingers** reach `TapHandler`, `DragHandler`, `Flickable`,
  `MultiPointTouchArea` and the rest, each finger for itself, and two of them
  a `PinchHandler`, on a touchscreen or on a touchpad. A pinch on a touchpad
  is the scene's under the pointer as it begins, until the fingers lift
  (`qml::exchange::tests::two_fingers_on_a_touchscreen_pinch`,
  `state::tests::real_client::exchange::a_touchpad_pinch_is_the_scenes_it_began_over`).
- **Dead keys and the compose key** type into a field what they type into an
  application, with the sequences of the locale (`LC_ALL`, `LC_CTYPE`, then
  `LANG`) and of `~/.XCompose`, and into the password of Solium's own lock. A
  sequence part of the way shows nothing
  (`input::tests::a_dead_key_types_its_letter_into_the_scene_once`).
- **The clipboard** is the session's. While a scene has the keyboard, the text
  an application copied is in Qt's clipboard before the paste that asks for
  it, and what a field copies, or a `TextEdit.copy()` does, is offered to
  applications, clipboard managers among them. An application is asked for
  nothing while no scene has the keyboard, a text longer than
  `clipboard.max_text` is not taken, and behind the lock there is no clipboard
  at all
  (`state::tests::real_client::exchange::what_an_application_copied_is_in_a_scenes_clipboard_before_it_pastes`,
  `state::tests::real_client::exchange::nothing_of_the_clipboard_is_behind_the_lock`).

**Something dragged out of an application** is dropped on a `DropArea`:

```qml
DropArea {
    anchors.fill: parent
    onDropped: drop => Solium.send("open", { files: drop.urls.map(String), text: drop.text })
}
```

`drag.formats`, `drag.hasUrls` and `drag.hasText` are known as it enters, so
`keys: ["text/uri-list"]` takes files and nothing else; `urls` and `text` are
there as it is dropped, which waits for the application to have written them.
Files and text are what is read; of any other format a scene knows only that it
is offered. The application is told its drag was called off, since it is no
other application that took it: a file is copied here, never moved.

**Something dragged out of a scene** goes to whatever takes it, an application
or another scene's `DropArea`:

```qml
DragHandler {
    target: null
    onActiveChanged: if (active)
        Solium.startDrag({ uris: ["file:///home/me/a.png"], text: "a.png" },
                         how => { if (how === "move") entry.remove() })
}
```

It is asked for while the item is pressed, with the pointer or a finger, and
takes the press from the scene, which hears it cancelled. The function is
called once with `"copy"`, `"move"`, or `""` when nothing took it, and with an
error when no drag began
(`state::tests::real_client::exchange::a_file_dragged_out_of_a_scene_is_dropped_on_an_application`).

<a id="thumbnails"></a>
### Live thumbnails

`Thumbnail` is a window, a monitor or a workspace, as it is this frame, at the
size of the item:

```qml
WindowList { id: windows }
Repeater {
    model: windows
    Thumbnail {
        required property var model
        window: model.id
        width: 240; height: width * sourceHeight / Math.max(1, sourceWidth)
        radius: 12
    }
}
```

| | |
|---|---|
| `window` | a window's `id`, its frame with it and no menus |
| `monitor` | a monitor's `name`, when `window` is not given |
| `workspace` | a workspace's `id`, when neither is: its windows where their layout has them, in view or not, over its monitors' background |
| `radius` | the corners it is cut to, or `Solium.radius` for four of them; `Solium.smoothing` eases them into the sides, as [below](#materials) |
| `color` | what is under a window that is see-through; the desktop under the scene when it is not given |
| `shown` | whether there is a picture: `false` for what is not there, and for a private window. A window still loading has one, of its loading scene |
| `sourceWidth`, `sourceHeight` | the size of what it pictures, and the item's implicit size |
| `place` | where what it pictures is, in the scene's own coordinates |
| `fit` | `"stretch"`, or `"cover"`: in its own proportions, from its top, whatever shape the item has (`thumbnail::tests::a_picture_that_covers_its_item_keeps_its_shape`) |
| `instead` | the item *is* the window: see [below](#window-card) |
| `source` | the part of the window the item shows, in the window's own logical pixels; all of it when not given |
| `texture` | the scene draws the window itself, on anything: see [below](#window-material) |

It is an item like any other: turned, scaled, clipped and faded, over what the
scene draws before it and under what it draws after it. The compositor draws
the picture through a hole the item keeps in its scene, so a window that draws
is drawn again in its thumbnails in the same frame and Qt draws nothing. The
picture is made once however many items show it, and again only when the window
draws; an item that is hidden or clipped away costs nothing, and a still
desktop with thumbnails on it sleeps
(`qml::region::tests::a_thumbnail_is_a_hole_in_its_scene_while_it_is_shown`,
`state::tests::real_client::thumbnails::only_an_item_that_is_drawn_wants_its_picture`).

A window marked private, with `private = true` in a window rule or
`sol.private(id)`, is in no thumbnail, not of its monitor either, and behind
the lock there are none
(`state::tests::real_client::thumbnails::a_private_window_is_in_no_thumbnail`,
`state::tests::real_client::thumbnails::nothing_is_pictured_behind_the_lock`).
A scene that pictures a monitor or a workspace is itself left out of those
pictures, which would otherwise hold themselves.

What a picture does not have: the glass or blur behind a translucent window in
a picture of that window alone, where `color` is, and the materials of other
scenes in a picture of a monitor. A `ShaderEffect` or a `layer` over the item
sees the hole and not the picture, unless it is a [`texture`](#window-material).
On a card, a `Rectangle` of one colour the
item is in, nothing of the desktop shows through the edge of the picture or
through one whose own `opacity` is below 1
(`thumbnail::tests::nothing_of_the_desktop_shows_round_a_picture_on_an_opaque_card`);
over anything else the scene draws under it, a little does.

<a id="window-material"></a>
### A window to draw on anything

With `texture: true` a `Thumbnail` is a texture of its scene, with the live
window in it. Whatever Qt can draw with a texture, it can draw with a window: a
`ShaderEffect`, a `layer.effect`, an `Image`'s place in a particle system, a
mesh of your own, a room in Qt Quick 3D. With `instead: true` beside it that is
the window, and there is no other on the screen. So a motion nothing here has
thought of is a scene:

```qml
property real t: 0    // 0 the window where it is, 1 wherever you take it
Behavior on t { SpringAnimation { spring: 3; damping: 0.4 } }

Thumbnail {
    id: live
    window: scene.held
    visible: false        // what is made of it is seen, and not the item
    texture: true
    instead: true
}
ShaderEffect {
    x: live.place.x; y: live.place.y
    width: live.place.width; height: live.place.height
    visible: live.ready
    property var source: live
    property real t: scene.t
    fragmentShader: "wave.frag.qsb"
}
```

and in three dimensions, `Texture { sourceItem: live }` in any material.
[examples/window-material](https://github.com/Lilium-Linux/solium/tree/stage/examples/window-material)
is a whole one: a window that rolls up into a ball, is turned in the hand and
opens again, in one QML file and two short shaders. A `CustomMaterial` takes its
shaders as they are written; a `ShaderEffect` wants them made ready once, with
`qsb --glsl "300 es,330" --hlsl 50 --msl 12 -o wave.frag.qsb wave.frag`.

What makes one good is what goes wrong in it, and that is the same for all:

- **The start and the end are the window.** At `t` 0 draw it at `place`, where it
  is in the scene, pixel for pixel. The window goes from the desktop once the
  scene has the texture and not before, and is back in the frame the item no
  longer pictures it or is not `instead`
  (`state::tests::real_client::thumbnails::a_window_lent_to_a_scene_goes_once_the_scene_has_it`).
  Show what you draw by `ready`, which is that same frame.
- **One number, and nothing waits for it.** A motion that is a function of `t`
  is turned round, caught by a hand or sent elsewhere at any moment, by changing
  where `t` is going. Two animations one after another are not.
- **The window changes meanwhile.** It goes on drawing, and the texture with it. It
  may take another size: `place` is where and how large it is now, so lay out by
  it and not by what it was at the start.
- **It may close meanwhile.** Then `closed` is true, `shown` is false, and the
  last picture stays for you to end with, until the item is given another
  window, is no `texture` any more or goes. A window that became private, or the
  lock, leaves none
  (`state::tests::real_client::thumbnails::an_item_hears_that_its_window_has_closed`).
- **It may have no texture.** A scene drawn without a GPU is lent none: `ready`
  stays false, the window stays where it is, and an item that is `visible`
  shows it as any other `Thumbnail` does
  (`qml::region::tests::a_thumbnail_asked_for_as_a_texture_says_so`).

What it costs: the window is copied once in a frame it drew in, and never
otherwise, and the scene is drawn again for it, which a `Thumbnail` without
`texture` does not ask. The scene has the window as it was a frame ago. So for a
picture in a rectangle, leave `texture` out. The item takes no input for the
window: a press on what you draw is your scene's.

<a id="window-card"></a>
### An item that is a window

A dock's icon, a player in a bar, a tile of a launcher: an item that grows into
a window and comes back to be the item, in the hand or by itself. There is one
of it. `WindowCard` is such an item:

```qml
import QtQuick
import Solium

Row {
    spacing: 8
    WindowList { id: windows; monitor: Solium.monitor.name }
    Repeater {
        model: windows
        WindowCard {
            id: card
            required property var model
            width: 48; height: 48; radius: 12
            window: model.id
            Image {
                anchors.centerIn: parent
                width: Math.min(parent.width, parent.height); height: width
                source: "image://solium/icon/" + Apps.get(card.model.appId).icon + "?size=128"
                opacity: 1 - 3 * card.progress
            }
        }
    }
}
```

A tap opens it, a pull takes it out under the hand, and let go it flies on with
the hand's speed to the end it is nearer. It can be caught on its way and turned
round. Whatever puts the window away, a key, its own button, the application,
brings it back here, and a window that is opened from here comes out of here
while it is still loading
(`qml::hosted::tests::a_window_card_goes_between_its_item_and_its_window`).

**Nothing in it is timed, and nothing in yours should be.** The card's size is
a spring's, and its content is laid out by the size it has in this frame and by
`progress`. So say what is there at each size, and not when. What is drawn in the
card is over the window's picture, so have it gone before the window is to be
read, and nobody sees the one through the other.

| | |
|---|---|
| `window` | the window's `id`; `0`, and it is an item like any other |
| `radius`, `windowRadius` | its corners as the item, and as the window |
| `progress` | how much of it is the window, 0 to 1 |
| `stops`, `stage` | places it also stops at on the way, `{ x, y, width, height, radius }` in the scene, such as a bar's player before its application; and where along them it is, 0 the item |
| `color`, `material` | what is under it. With the material your windows have, nothing changes as the card becomes the window |
| `pinAt`, `pinTo` | a square of the card and the square of the window held to it: see [below](#window-card-pin) |
| `pinned` | where the two are in the card in this frame |
| `spread` | how much the card has of the window's size, 0 to 1, past the item's and every stop's |
| `shown` | how much of the window's picture is there, by `spread` when not given |
| `view`, `viewRadius` | where in the card the whole window is laid, by the pin when not given, and its corners there |
| `stiffness`, `backStiffness` | the springs out and back |
| `pull`, `tapOpens` | how far a hand pulls it from a stop to the next, 0 for not at all; whether a tap opens it |
| `over` | the item it is laid over on its way; the scene when not given |
| `moving`, `held`, `away` | it is on its way, it is in a hand, it is the window and its place here is empty |
| `open()`, `close()`, `go(stop)` | send it |
| `take(x, y)`, `carry(x, y)`, `release(vx, vy)` | for a gesture of your own, in the scene's coordinates |
| `tapped`, `arrived` | signals |

Four things to know:

- **A window has one card, for as long as it lives.** Settle which item is its
  own once: a delegate that is made again on the way starts again. A launched
  window's row says its `appId` from its first frame
  (`state::tests::real_client::reflow_on_close::hosted::a_launched_window_says_its_application_while_it_loads`).
- The surface must cover where the card goes: one over the whole monitor, which
  takes presses only where an item does, and which is declared before a bar it
  is to be drawn over.
- What `stops` are made of must not go by the size the card has now, such as the
  height of a text that grows with it: each would change the other, with no end
  to it, and a scene that never finishes its frame holds up the desktop. Measure
  by what it is at that stop.
- What the configuration itself plays as a window is minimized or shown again
  is not seen, as the window is not there to play it. The same window is not
  also given a [morph](#window-morph).

[`examples/dock`](../examples/dock/README.md) is a dock made so, to copy.

<a id="window-card-pin"></a>
**Hold a place of the card and a place of the window together.** An icon is in
the dock and in the header your frames draw. Say where each has it, and the
window is laid in the card so that the two are one place in every frame
(`qml::hosted::tests::a_window_card_holds_a_place_of_its_window_to_one_of_its_own`):

```qml
WindowCard {
    id: card
    width: 48; height: 48; radius: 12
    window: model.id
    color: "#202226"
    pinAt: Qt.rect(body.width / 2 - 24, body.height / 2 - 24, 48, 48)
    pinTo: Qt.rect(12, 8, 20, 20)       // in the window, in its logical pixels
    Image {
        source: program.icon
        x: card.pinned.x; y: card.pinned.y
        width: card.pinned.width; height: width
    }
}
```

The window opens round the icon and closes round it. What is at `pinTo` is the
scene's to know: the compositor looks at no window's content. Not given, the
middle of the window is held.

- What you draw at `pinned` is over the same thing in the window, so it need not
  fade.
- Give the card an opaque `color` until it is nearly the window. A half-there
  picture is then seen on the card and not on the desktop.
- Have the item's words gone before the window's come: say both by `spread`,
  one after the other.

**A transition of your own** needs only the one thing `WindowCard` stands on, a
`Thumbnail` with `instead`:

```qml
Thumbnail {
    window: model.id
    instead: true
    visible: turning.running        // while it is there, the window is not
    // `place` is where the window is: begin or end there.
    x: place.x; y: place.y; width: place.width; height: place.height
    fit: "cover"
    rotation: turning.angle
}
```

While the item is drawn, the window is drawn nowhere else and takes no press; in
the frame the item goes, the window is in its place. The compositor settles both
after the scene is laid out and before anything of the frame is drawn, so no
frame has both and none has neither
(`state::tests::real_client::thumbnails::a_window_an_item_is_there_instead_of_is_drawn_nowhere_else`,
`state::tests::real_client::thumbnails::a_window_is_back_in_its_place_in_the_frame_its_item_goes`).
So there is nothing to agree on with the window: end where `place` is
(`state::tests::real_client::thumbnails::a_thumbnail_hears_where_its_window_is`),
with the corners and the material of your windows, and hide the item. Turn it,
bend it, cut it in pieces on the way: it is an item.

A window that is put away by `Solium.send("windows.minimize", { id })` and
brought by `"windows.focus"` keeps its picture either way.

Where `Solium.morph` below is enough, it is less to write: name an item and a
window, and the compositor flies between them. It is not for the hand, and the
flight is the compositor's and not yours.

<a id="morphs"></a>
### One thing in two scenes

A bar's clock that becomes the calendar, a pill that grows into a launcher, a
dock's icon that opens as a card: two items of two scenes, or of one, which are
the same thing. Give both the same name, and say when the thing is at the
second:

```qml
// In the bar.
Rectangle { color: "#4014161c"; radius: 16; Solium.material: "glass"
    Solium.morph.name: "launcher" }

// In the launcher's own scene, on another layer.
Rectangle { color: "#5014161c"; radius: 28; Solium.material: "glass"
    Solium.morph.name: "launcher"
    Solium.morph.active: Solium.data.launcher ?? false }
```

| | |
|---|---|
| `Solium.morph.name` | what the thing is called, on this monitor |
| `Solium.morph.active` | whether it may be here; `true` when not given. It is at the end that became active last, and an end that says so comes before one that is only by default |
| `Solium.morph.keep` | the item stays drawn and takes input while the thing is elsewhere, as a dock's icon does under its launcher |
| `Solium.morph.stiffness`, `damping`, `mass` | the spring that brings it here; 300, 34.65 and 1, which arrives without passing its end |
| `Solium.morph.progress` | how much of it is here, 0 to 1, to fade a backdrop or move the rest of the scene by |
| `Solium.morph.flying` | whether it is on its way here or away |

It goes as one box. Its place, size, turn, corners and their
`Solium.smoothing`, colour and opacity go from the one item's to the other's, the two items' pictures dissolve inside it, each
live, and its material goes with it in the same frame. It sets out looking
exactly as the item it leaves and lands exactly as the one it reaches
(`qml::morph::tests::a_thing_goes_from_one_scene_to_the_other`,
`qml::morph::tests::a_material_goes_with_the_thing`). Sent back half way, it
turns round from where it is with the speed it has
(`qml::morph::tests::a_thing_sent_back_half_way_keeps_its_speed`), and sent on
to a third item it goes there with what of that speed is toward it
(`qml::morph::tests::a_thing_sent_on_to_a_third_keeps_its_speed`). Both ends may
move meanwhile. A spring that never comes to rest is ended after ten seconds.

The item the thing is not at is not drawn and takes no press or key, so it
needs no `visible` or `opacity` of its own, and while the thing is on its way
neither takes a press
(`qml::morph::tests::an_end_the_thing_is_not_at_takes_no_press`); the keyboard
is the one's it goes to from the first frame. Nothing of this costs anything
while nothing is on its way.

What it goes by, and what it does not do:

- The two are on one monitor. A thing active on every monitor is one on each.
- Each scene draws its own end, so a box outside a scene's surface, one
  declared `on` a rect, is cut off there.
- The box takes the item's `color` when the item is a `Rectangle`; any other
  item only dissolves into the other.
- What is drawn outside the item's own bounds, a shadow, is not in the picture.
- A scene that is taken away or reloaded takes its end with it: the thing is
  then at once where it still has an item. Keep both surfaces declared.
- Drawing QML in software, the pictures are cut to the box and not to its
  rounded corners.

[`examples/shell`](../examples/shell/README.md) is a bar and a window switcher
made so, with materials and live thumbnails.

<a id="window-morph"></a>
### A widget that opens as a window

One of the two may be a window: a bar's player that becomes one, a dock's icon
its application comes out of. The item is named as above, and the window by the
configuration:

```lua
-- A scene of yours, as an ordinary window.
sol.window("clock", { scene = "Clock.qml", w = 300, h = 360, morph = "clock" })
-- Any application's, as it opens, or by a window rule's `morph`.
sol.on("open", function(id) sol.morph(id, "clock") end)
```

```qml
// In the bar.
Rectangle { radius: 16; color: "#1b1d24"
    Solium.morph.name: "clock"
    Face { width: 20; Solium.morph.part: "face" } }

// In Clock.qml.
Face { width: 200; Solium.morph.part: "face" }
```

The window opens out of the item, and closing or minimizing it takes it back
there; the item's place is empty meanwhile. All the way it is one body: one
rectangle that goes from the item's place, size and corners to the window's,
the item's `Solium.smoothing` easing off to the window's arcs on the way,
leaning a little as it does, with the window's glass, border and shadow round
it. The item's picture and the window's lie in it, each at the body's width and
its own proportions, and blend for a while near the item. Its height is a
little ahead of its width, so a text beside a picture in the one is soon beneath
it in the other, and passes under it where the two meet. Items of both with
one `part` are one item that goes from its place in the one picture to its place
in the other, drawn once: it is there soon after the pictures have blended, and
from then on the window is one sheet. A text too long for the room it has on the
way fades before its end. The first frame is the item and the last one the window, to
the pixel
(`state::tests::real_client::reflow_on_close::flights::a_window_comes_out_of_its_item_and_goes_back`).

| | |
|---|---|
| `Solium.morph.part` | in the named item, and anywhere in a window of yours: what the item is a part of the thing as |
| `Solium.morph.fit` | how a part's picture lies in a place of another shape: `"cover"`, `"start"` (its height kept, from its left) or `"stretch"`; an `Image` covers, a `Text` starts and anything else stretches when not given |
| `Solium.morph.progress`, `flying` | in the item, how much of the thing is there; in any item of the window with a `part`, how much is the window |

It can change its mind. Closed half way out, or opened half way back, it turns
round where it is with the speed it has
(`state::tests::real_client::reflow_on_close::flights::a_flight_is_turned_round_where_it_is`). It goes back from wherever the
window is by then (`state::tests::real_client::reflow_on_close::flights::a_moved_window_goes_back_from_where_it_is`), and a
close the application refuses brings it out again
(`state::tests::real_client::reflow_on_close::flights::a_refused_close_brings_the_window_out_again`). A press on the way is the
item's on the first half and the window's on the second, at what is drawn there
(`state::tests::real_client::reflow_on_close::flights::a_press_in_flight_lands_on_the_nearer_end`). With the item gone by then
it fades where it is, and a window whose item is not on its monitor opens and
closes as any other
(`state::tests::real_client::reflow_on_close::flights::with_the_item_gone_the_window_fades_on_its_way_back`).

`config.morph` is how long each way takes, when the pictures blend, how far its
height is ahead and how far the body leans: see [ricing.md](ricing.md#widget-window).

A window of `sol.window` is a window in everything: a layout places it, rules
match its `app_id` (`"solium."` and its name when it has none of its own), it is
in `sol.windows()` and the switcher, in your frame, and closed as any is
(`state::tests::real_client::reflow_on_close::window_scenes::a_scene_is_a_window`).
What its scene sends with `Solium.send` is a `surface` event under its name, and
while it has the keyboard its focused item has the keys
(`state::tests::real_client::reflow_on_close::window_scenes::a_focused_scene_window_has_the_keys`).

What it does not do:

- An application's window has no parts: its one picture blends with the item's.
- A window that stands in space, in a group with a pose, or bent, opens and
  closes as any other.
- A window that is on screen before its application has said its name cannot be
  matched by it yet: a rule's `morph` takes such a one back, and for it to come
  out too, name it in an `open` handler, which hears of it first.
- `Solium.material` in the scene of such a window draws nothing. Its glass is
  its frame's, and rules with `part = "pane"` and `"client"` apply to it.
- A part is drawn as the scene draws it. A rule that replaces the `client` of
  the window with something else, a transparency say, is not applied to a part
  until it lands, so leave such a window out of it.
- Name an item on a surface that covers where the item is drawn, and nothing of
  the item outside its bounds.

[`examples/widget-window`](../examples/widget-window/README.md) is a bar's clock
that opens so, in three short files.

<a id="popouts"></a>
### A menu that leaves its scene

A bar is a strip, and its menu is not: what is in a `Popout` is a scene of its
own, as large as it is, which the compositor puts beside an item and over every
window and every other surface, whatever the bounds of the scene it is written
in.

```qml
Rectangle {
    id: button
    property bool menu: false
    TapHandler { onTapped: button.menu = true }

    Popout {
        open: button.menu || (item?.opacity ?? 0) > 0
        edge: "bottom"; align: "end"; gap: 8
        onDismissed: button.menu = false

        Rectangle { width: 240; height: 320; radius: 16
            color: "#50101218"; Solium.material: "glass"
            opacity: button.menu ? 1 : 0
            Behavior on opacity { NumberAnimation { duration: 150 } }
        }
    }
}
```

| | |
|---|---|
| `open` | whether it is there. Its scene is made when it opens and goes when it closes, so one that fades away stays open until it has, as above |
| `anchor` | the item it is beside; the one it is written in when not given. It follows it, in the same frame |
| `edge` | the side of the anchor it is on: `"bottom"` (the default), `"top"`, `"left"` or `"right"` |
| `align` | where along that side: `"start"` (the default), `"center"` or `"end"` |
| `gap` | how far from the anchor, in pixels |
| `side` | the side it came to be on, to point an arrow or to grow from |
| `grab` | whether it holds the pointer while it is open; `true` when not given |
| `dismissed` | a press fell outside it, and the scene closes it or does not |
| `item` | what is in it, while it is open |

It is on its monitor whole. With no room on the side it asks for it goes to the
other, when there is more there, and along the monitor's edges it slides until
it fits
(`state::popouts::tests::a_popout_flips_and_slides_to_stay_on_its_monitor`).

What is in it is written in the scene round it and reads everything of it, its
ids and its properties, and is otherwise a scene like any: materials,
thumbnails, `Solium.send`, which Lua hears from the surface it is written in,
and the keyboard
(`qml::popout::tests::what_is_in_a_popout_is_a_scene_of_its_own`,
`state::tests::real_client::reflow_on_close::hosted::a_popout_speaks_as_the_surface_it_is_written_in`).
The surface's own `outside_click` says what becomes of a press that dismisses
it. A popout in a popout is a submenu: it has no grab of its own, since a press
in it is inside the first one's
(`state::tests::real_client::reflow_on_close::hosted::a_press_in_a_popout_of_a_popout_is_inside_the_first_ones_grab`).

What is drawn outside its root item's bounds, a shadow, is cut off, and so is a
morph on its way into it: give the root room for either. A window's frame and
the lock's scenes open none.

<a id="data"></a>
**Data of your own.** `sol.publish(name, value)` in Lua is
`Solium.data.<name>` in every scene, on every monitor and in every window
frame ([#474](https://github.com/Lilium-Linux/solium/issues/474)): a table is
the object or the list it is, and a name nothing has published is
`undefined`, so a scene can be written before the Lua that feeds it. Only the
bindings that read a name run when it changes, in the next frame, and a value
equal to the one before it changes nothing
(`qml::data::tests::only_what_reads_a_name_hears_it_change`,
`models::data::tests::only_a_changed_value_is_told`). A reload starts with
none, and a value the new configuration publishes again, the same, was never
gone
(`models::data::tests::a_reload_takes_away_what_is_not_published_again`).
A scene drawn over the lock reads none of them.

A scene asks with `Solium.request(action, data, callback)`, and
`sol.answer(action, fn)` in Lua answers it, at once or later:

```lua
sol.publish("uptime", { days = 3 })
sol.answer("files.recent", function(data, reply)
    sol.read(data.list, function(text, err) reply(text, err) end)
end)
```

```qml
Text { text: (Solium.data.uptime?.days ?? 0) + " days" }
Button { onClicked: Solium.request("files.recent", { list: "~/recent" },
                                   (text, error) => view.text = error ?? text) }
```

The callback hears the value, or `undefined` and what went wrong: the
function raised an error, nothing answers that action, or the configuration
was loaded again first
(`qml::data::tests::a_request_is_queued_and_its_callback_hears_the_answer`,
`script::tests::scenes::a_scenes_request_is_answered_now_or_later`,
`state::tests::scenes::a_request_nothing_answers_is_refused`). An item that is
gone by then hears nothing. A window manager that is no Lua has the same
([window-managers.md](window-managers.md#values-for-the-scenes)).

<a id="materials"></a>
**Materials.** An item names an effect, and the compositor draws it behind
the item, inside the item's own rounded shape
([#199](https://github.com/Lilium-Linux/solium/issues/199)):

```qml
Rectangle {
    id: card
    radius: 24
    color: Solium.materialState === "full" ? "#30ffffff" : "#e0202020"
    Solium.region: "quick-settings"
    Solium.material: ({ effect: "glass", tint: Qt.rgba(0, 0, 0, root.shade) })
}
```

`Solium.material` is what a rule's `effect` is: a name, `"blur"`; a name with
its params; or a list of them, a chain
(`effect::rules::tests::a_material_is_read_as_a_rules_effect_is`). Any folder
of `~/.config/solium/effects/` will do as well as the shipped `glass` and
`blur`, and a QML colour is the four numbers a colour param takes
(`qml::region::tests::a_materials_colour_is_four_numbers`). `{ effect: "blur",
source: "live" }` reads the windows under the item and not only the
wallpaper. A material is behind its item and never sees the scene's own
pixels; an effect that reads `self` is refused. What is wrong with one is on
the problems overlay under its surface and its region
(`state::tests::real_client::regions::a_material_that_does_not_bind_is_a_problem_and_off`).

It is drawn where the scene draws the item in the same frame: after the
frame's animations have moved and the items are laid out, before anything is
drawn. A card that slides, grows, fades, turns, or is carried or clipped by
what it is in has its glass with it
(`qml::region::tests::a_region_is_where_its_item_is_drawn`,
`state::tests::real_client::regions::a_material_is_drawn_behind_its_item`).
Its corners are the item's own `radius`, or its `topLeftRadius` and the rest;
`Solium.radius`, a number or a list of four (top-left, top-right,
bottom-right, bottom-left), says them for an item that has none
(`qml::region::tests::an_items_radius_is_its_regions`).

`Solium.smoothing`, 0 to 1, eases those corners into the sides instead of
meeting them at once: 0, the default, is an arc of a circle, and at `s` a
corner of radius `r` leaves each side `r * (1 + s)` from the box's corner, or
from the middle of the side where it is shorter, with the corner's own middle
still on the circle of radius `r`. A circle stays a circle and a pill's tips
stay round. It shapes what the compositor cuts to the item's radius, which is
the picture a `Thumbnail` shows and the item's material; what the item draws
itself, a `Rectangle`'s own `radius`, keeps its arcs. It may be animated.
A value out of range is clamped to it, and said once for the item
(`qml::region::tests::an_items_smoothing_is_its_regions`). Materials that
lie over each other are drawn as their items are painted, by `z` and then as
declared, whichever was made first
(`qml::region::tests::regions_are_read_in_the_order_their_items_are_painted`).
A param bound to
something that animates costs the effect's run and nothing else: no file is
read and no shader compiled
(`state::tests::real_client::regions::a_material_whose_param_moves_keeps_its_slot`).
A hidden item costs nothing, and a still scene draws no frame.

`Solium.materialState` is `"full"` while something is drawn behind the item
and `"off"` while it is not: there is no such effect, it failed, a rule took
it away, or the session has no GPU. Bind the plain colour to it, as above, and
the item is never text over nothing; it is told in the frame the change is in
(`state::tests::real_client::regions::an_item_hears_that_its_material_is_drawn_and_that_it_is_not`).

`Solium.region` names the item for your rules, which beat its material:

```lua
sol.effects({ rules = {
    { match = { surface = "shell" }, part = "region:quick-settings", slot = "behind",
      effect = { "glass", tint = { 0.1, 0.1, 0.1, 0.4 } } },
    -- nothing behind it while a window fills the monitor
    { match = { surface = "shell", fullscreen = true }, part = "region:*",
      slot = "behind", effect = false },
} })
```

A named item needs no material of its own to be given one, or to have
something drawn in `front` of it
(`state::tests::real_client::regions::a_users_rule_replaces_a_material_or_takes_it_away`,
`state::tests::real_client::regions::a_rule_turns_a_material_off_over_a_fullscreen_window`).
An item of a scene with no monitor, a pane's layer, the lock and the
pointer's among them, has no material: `materialState` stays `"off"`
(`qml::pointer::tests::a_region_and_a_material_are_accepted_and_materials_are_off`).
Nor has one in a scene that a group turns in three dimensions, while it is
turned.

**Its monitor, live.** `Solium.monitor` is the row of the monitor this
instance is on: `name`, `whole` and `area` (rectangles in the global space,
`area` being the work area), `scale`, `transform`, `primary`, and `present`
(`valid` reads the same). It changes in place, once per frame and all at once,
when the monitor does, and a monitor that goes reads `present: false` and
keeps its name; the same monitor coming back is the same row again
(`qml::hosted::tests::a_published_monitor_reaches_solium_monitor_in_its_scene`).
Until the compositor publishes a monitor, its row carries only the `name`, and
`present` and `valid` read false
(`qml::hosted::tests::the_attached_type_shares_the_solium_uri_with_the_shipped_module`).
A scene that wants its own coordinates subtracts `whole.x` and `whole.y`.
`transform` is spelled as `sol.monitors()` spells it: `"normal"`, `"_90"`,
`"_180"`, `"_270"`, `"flipped"`, `"flipped90"`, `"flipped180"` or
`"flipped270"`, and not `"90"` or `"flipped-90"` as `sol.monitors{ ... }` takes
it (`models::monitors::tests::a_turned_monitor_row_names_its_transform_as_smithay_does`).
`Monitors` is every monitor, as a list model with the same roles and a
`count`, and `Monitors.get(name)` one of them; a changed value is one
`dataChanged` for that role alone
(`qml::hosted::tests::the_monitors_model_lists_every_row_and_changes_one_role_at_a_time`).
Rows also say what is `reserved` on each edge (`top`, `right`, `bottom` and
`left`: what the work area lost there, layer-shell zones and hosted reserves
together), whether the monitor's `power` is `"on"` or `"off"`, whether the
`pointer` is on it and whether it is the `active` one, the monitor in front of
you (`models::monitors::tests::a_monitor_row_says_what_is_reserved_and_where_the_pointer_is`,
`models::monitors::tests::on_two_monitors_only_the_pointers_is_active_and_each_says_its_own_edges`).
`Monitors.get(name)` of a monitor that is not there answers a row carrying
only that name, which becomes the monitor when it is plugged in; one that
goes leaves the list and keeps its last values, so read `present` before them
(`qml::hosted::tests::the_monitors_model_lists_every_row_and_changes_one_role_at_a_time`).
In a delegate of `Monitors`, `scale` and `transform` are the delegate item's
own properties, so read those two as `model.scale` and `model.transform`
(`qml::hosted::tests::a_monitors_delegate_reads_scale_and_transform_through_model`).
The rows are published with a frame, so while every monitor is off none is
published, and `power` reads `"off"` only while another monitor is drawn.

**Windows, live.** `Windows` is every window, a list model built from the
compositor's own panes and updated in place once per frame: `id`, `title`,
`appId` (while it loads, the entry it was launched from), `pid`, `xwayland`,
`monitor`, `workspace`, `focused`, `focusOrder`
(0 is the most recently focused, and a window that closes leaves no gap),
`urgent` (it asked for attention nobody could see, until it is focused),
`fullscreen` and `maximized` (as the compositor last set them, without
waiting for the application), `modal`,
`parent`, `state` (`loading` from the click, `shown`, `closing`), `onStage`
and `minimized` (#30;
`state::tests::real_client::reflow_on_close::minimize::sol_minimize_marks_the_row_fires_once_and_leaves_the_client_mapped`)
(`state::tests::real_client::reflow_on_close::hosted::a_window_row_carries_where_it_lives_and_its_focus`,
`state::tests::real_client::reflow_on_close::hosted::focus_order_is_most_recent_first`,
`state::tests::real_client::reflow_on_close::hosted::a_closed_window_leaves_no_gap_in_focus_order`,
`state::tests::real_client::reflow_on_close::keyboard_at_open::a_refused_activation_marks_the_window_urgent_until_it_is_focused`,
`state::tests::real_client::reflow_on_close::keyboard_at_open::a_genuine_activation_of_a_window_its_own_frame_hides_does_not_keep_the_keyboard`,
`state::tests::real_client::reflow_on_close::hosted::a_maximised_window_reads_maximized_at_once`).
In a delegate they are `model.id`, `model.state` and `model.parent`: `id` is
QML's own word, and the item's own `state` and `parent` win over the roles
(`qml::hosted::tests::a_delegate_reads_id_state_and_parent_through_model`).
A window is listed from the moment it is launched, before its application
draws, unless `loading.reserves_a_slot` is off; until then it has no `pid`,
which reads `-1`
(`state::tests::real_client::reflow_on_close::hosted::a_window_still_loading_is_listed_as_loading`).
An X11 window's `pid` is the process Xwayland names for the window's own X
connection, `-1` when it names none, and never Xwayland's own
(`models::windows::tests::an_x11_window_is_never_given_the_pid_of_its_connection`).
`workspace` is the first workspace the configuration declared the window on
(below), and reads `""` until a declaration names it
(`state::tests::real_client::reflow_on_close::hosted::workspace_rows_count_their_windows_and_say_which_is_shown`).
It is the workspace's `id`, not its `<group>/<id>` key, and a group's ids are
not unique across monitors ("2" exists in every group), so filtering on it
without also filtering on `monitor` lists workspace 2 of every monitor.
`WindowList { monitor: Solium.monitor.name; sort: "mru" }` is a filtered,
sorted view, never reset: `monitor`, `workspace`, `app` and `onStage` filter,
an empty one (or `onStage` left unset) keeping every window, and `sort` is
`""`, the order windows opened, or `"mru"`, the most recently focused first.
A delegate on a `WorkspaceList` binding `workspace: model.key` matches
nothing, since `key` is the `<group>/<id>` row key and `workspace` wants the
`id` alone: `WindowList { monitor: Solium.monitor.name; workspace: model.id }`,
or read the workspace row's own `windows` list instead.
`Windows.focused` is never null and follows focus, and with no window focused
it reads `present: false` and is empty, not the window focused last
(`qml::hosted::tests::the_focused_facade_is_empty_with_nothing_focused`);
`Windows.get(id)` is one window's row, which reads `valid: false` once the
window has gone. It is a lookup with no change signal of its own, so a
binding reads `Windows.count` beside it, as `{ Windows.count; return
Windows.get(id) }` does, to be asked again as windows come and go. Rows say
where a window lives, not where it is drawn this frame
(`qml::hosted::tests::the_windows_model_filters_sorts_and_keeps_its_facades`).
A retired row (`valid: false`) is kept for 10 s after it leaves, then freed,
and nothing marks `count` changed at that moment — only a window or
workspace coming or going does. Read it again through `Windows.get(id)` (or
the workspace equivalent) rather than holding the row itself past that grace
period, or a reference kept in a `var` can outlive it.

**Workspaces, as the configuration has them.** The compositor does not know
what a workspace is: Lua declares them with `sol.workspaces`, and the shipped
`workspaces.lua` does so whenever they change
(`script::tests::the_shipped_workspaces_declare_what_each_monitor_shows`,
`script::tests::a_window_that_opens_is_declared_on_the_workspace_its_monitor_shows`).
`Workspaces` is every workspace declared, joined with the windows: `key`
(`<group>/<id>`), `id`, `name`, `col`, `row`, `group`, `monitors`, `active`
(its group shows it), `focused` (shown by the group of the monitor in front
of you), `occupied` (how many windows are on it), `urgent` and
`hasFullscreen` (of a window on it), `hidden` and `windows`
(`state::tests::real_client::reflow_on_close::hosted::workspace_rows_count_their_windows_and_say_which_is_shown`).
`WorkspaceList { monitor: Solium.monitor.name }` is one monitor's group,
`Workspaces.showing(name)` what that monitor shows, `Workspaces.current` what
the monitor in front of you shows, each empty, never null, while nothing is
shown, and `Workspaces.arrangement` the declared shape, `{ kind, columns,
rows }`. A per-monitor bar binds `showing(Solium.monitor.name)`: a singleton
cannot know which instance asks. `Solium.status` is the text `sol.status`
set, the same in every scene
(`qml::hosted::tests::the_workspaces_model_its_list_and_its_facades`,
`models::tests::publish_models_carries_the_workspaces_the_status_and_the_arrangement`).
A workspaces widget switches with `Solium.send("workspaces.go", { id:
model.id, monitor: Solium.monitor.name })`, and sends a window away with
`Solium.send("windows.send", { id: window.id, workspace: "2" })`, both
answered by `workspaces.lua`
(`script::tests::a_workspaces_go_from_a_scene_switches_the_monitor_it_names`,
`script::tests::a_windows_send_from_a_scene_moves_the_window_it_names`).
Each takes that form only, a workspace being a whole number or its digits,
and `windows.send` only for a window that is open; any other form,
`{ id, monitor }` or a workspace `2.5` among them, moves nothing and is logged
(`script::tests::a_workspaces_go_from_a_scene_switches_the_monitor_it_names`,
`script::tests::a_windows_send_names_its_window_by_number_or_digits_and_logs_any_other_form`).
A declaration naming a monitor or a window the compositor does not have
leaves it out, with any group left with no monitor, and so does one
declaring a workspace twice among the groups that stay, keeping the first;
the log names each once
(`models::workspaces::tests::a_declaration_naming_an_unknown_monitor_or_window_drops_them`,
`models::workspaces::tests::an_unknown_monitor_or_window_is_logged_once_per_name`,
`models::workspaces::tests::a_workspace_declared_twice_is_one_row`,
`models::workspaces::tests::a_workspace_of_a_group_left_out_is_not_logged_as_declared_twice`).

### A world the window manager moves

`Solium.groups` is every group a window manager declared, by its name, each
with the numbers its `present-group` has it at this frame: its pose (`x`,
`y`, `z`, `rotateX`, `rotateY`, `rotateZ`, `scale`, `originX`, `originY`,
`originZ`, `perspective`), its displacement (`dx`, `dy`) and its `opacity`.
They are read at the instant the frame is drawn at, the one the compositor
draws the groups' windows at, so a scene that builds a world from them (a
room in Qt Quick 3D whose camera is where the window manager's camera groups
are) has its walls where the windows the groups hang on them are, through
every frame of a spring
(`models::groups::tests::a_groups_pose_is_its_numbers_at_the_instant_asked`,
`qml::hosted::tests::a_published_group_reaches_solium_groups`).
`examples/space/qml/Room/Room.qml` reads four groups so. Qt Quick 3D needs
QML on the GPU: on the hardware that is the default, and nested it is
`SOLIUM_QML=gpu`, which renders scenes into buffers from the host's render
node.

**Installed applications, and their icons.** `Apps` (03 §3.2.13) is every
installed, visible application (`NoDisplay` and `Hidden` entries are left out
at the source, not filtered in a scene), a row model like `Windows` and
`Workspaces`: `entries` is itself (so `ListView { model: Apps.entries }` and
`ListView { model: Apps }` are the same list), and `Apps.get(id)` a facade
that is never null, with `valid` false for an id nothing installed answers --
so a pinned app that was removed is a ghost, not a hole, the same Ruling 17
convention `Windows` and `Workspaces` already keep. `Apps.ready` is false
until the first scan completes. A row: `id` (the desktop file id), `name`,
`genericName`, `icon` (its name, which `"image://solium/icon/" + icon` draws in
an `Image`), `categories`, `keywords`. A scene launches one with
`Solium.send("apps.launch", { id })`, routed to the compositor's existing
spawn path (`launch.rs`) the same way `windows.focus` is; a running app is
found by joining `Windows`' `appId` to an `Apps` row's `id` in the scene or in
Lua, not by anything `Apps` itself tracks (no `running`, no `windowCount`
here yet; one `WindowList` per app does that join). `sol.apps()` is the
same list, read from Lua, for config written against what is actually
installed -- but, like `sol.windows()` and
`sol.monitors()`, only meaningfully inside a dispatch: a `.lua` file's top
level runs before the first real snapshot arrives, so `sol.apps()` there
reads empty.
`image://solium/icon/<name>?size=48&scale=2` is the one provider behind
`Apps`' own `icon` and anything else a scene wants a theme icon for, by
plain name (an absolute path is refused, not resolved -- P1, `icon.rs`'s
module doc). What is cut from this version of both: inotify (a scan is
redone wholesale, synchronously, at startup and on a reload, not on every
directory change); a cache in the icon provider (every request re-walks the
theme chain); `sol.icons{ theme = ... }` (the theme is always GTK's
`settings.ini`, then Adwaita, then hicolor); SVG rasterises only where the
Qt installation has the `imageformats/libqsvg` plugin, which this project's
own container image does not ship, so a PNG icon resolves everywhere this
builds and an SVG-only one falls back to the default glyph there.

**The desktop folder, live.** `Folder` (04-ui.md §4.9) is every entry of
`Solium.dirs.desktop`, a row model like `Apps`: `uri`, `name`, `displayName`
(a launcher's own `Name=`, else `name`), `mime`, `icon` (ready for
`image://solium/icon/`, as `Apps`' own is), `isDir`, `isLauncher`, `trusted`,
`hidden` and `modified`. Unlike `Apps`, a row that leaves the folder is gone
outright, not a ghost (nothing pins a desktop file the way a dock pins an
app id), and unlike `Apps`' wholesale rescan on a reload only, `Folder` is
live: `crate::folder::Watcher` holds one inotify watch on the directory,
registered with the compositor event loop so changes wake an idle session.
A change triggers a full folder rescan,
exactly the way `Apps` already prefers a simple rescan over incremental
tracking. Empty, and costing nothing to watch or scan, with
`Solium.dirs.desktop` empty. `Solium.dirs.desktop` is `$XDG_DESKTOP_DIR`, or
the same key read from `user-dirs.dirs`, empty when neither names one or it
names `$HOME` itself -- a user whose whole home is "the desktop" gets no
icons drawn over every file in it (`crate::folder::desktop_dir`).

**Notifications, live** (#346). `Notifications` is what Solium's
notification server holds: `banners` and `history`, two row models newest
first, and `dnd`, `serving`, `available` and `owner`. A row has `id`,
`revision`, `appName`, `appIcon`, `desktopId`, `window` and `monitor` (the
sender's window, joined by its process), `summary`, `body`, `bodyRich`
(markup safe for `Text.StyledText`), `image`
(`image://solium/notification/<id>/<revision>`, decoded and capped by Solium,
never by Qt), `icon` (`image://solium/icon/<name>`), `urgency`, `category`,
`actions`, `hasDefault`, `resident`, `transient`, `received`, `held` and
`state`. Its calls (`n.hold()`, `n.release()`, `n.dismiss()`,
`n.invoke(key)`, and `Notifications.dismissAll()` and `setDnd(on)`) go
straight to the server, never through a `surface` listener, and Lua hears each
as a `notifications` event with `origin = "scene"`. Unlike the other models,
the lock's scenes and the pointer's read it in full: notifications show on the
lock. [ricing.md](ricing.md#notifications) has a banner, and the Lua side.

**Audio, live** (#347). `Audio` is what Solium reads of PipeWire:
`output` and `input`, facades that are never null and follow the default
device, `outputs` and `inputs`, row models of every sink and source, and
`available` and `ready`. An endpoint has `id` (Solium's, kept by
`node.name` across replugs), `name`, `label`, `kind`, `icon`, `volume`
(perceptual, as `wpctl` shows it), `muted`, `pending`, `max`, `step`,
`isDefault`, `portLabel`, `portKind`, `state` and `direction`. Its calls
(`setVolume`, `adjust`, `setMuted`, `toggleMuted`, `makeDefault`) go straight
to the service, which writes one change at a time per device, the newest, and
tells Lua with `origin = "scene"`. `streams` (#416) is a row model of every
application's playback stream: `id`, `label`, `app`, `appId`, `binary`, `pid`,
`mediaName`, `icon`, `windows` (the ids of the windows it is), and the
volume, `muted` and calls of an endpoint but `makeDefault`.
`forWindow(id)` is a facade, never null, of one window's streams as one,
`present` while it has any, every call setting all of them; the same object
for the same window while a scene holds it. The lock's scenes read an `Audio`
with no streams, and every `forWindow` absent. [ricing.md](ricing.md#volume)
has a slider, a window's volume and the Lua side.

**The tray, live** (#363). `Tray` is what Solium, as the session's
`org.kde.StatusNotifierWatcher` and its host, holds of the items applications
register: `items`, a row model in the order they arrived, and `available`,
`serving` and `owner`. An item has `id`, `service`, `itemId`, `category`,
`title`, `status`, `icon` (attention-aware), `iconName`, `attentionIcon`,
`overlayIcon` (`image://solium/tray/<id>/<kind>/<revision>` for pixels the
item sent or a PNG in its own `IconThemePath`, decoded and capped by Solium;
`image://solium/icon/<name>` for a theme icon), `tooltipTitle`,
`tooltipBody`, `itemIsMenu`, `hasMenu`, `menuOpen` and `menu`, its
`com.canonical.dbusmenu` menu as a tree of entries while it is open. Its calls
(`activate`, `secondaryActivate`, `scroll`, `contextMenu`, `openMenu`,
`closeMenu`, `clickMenu`, `openSubmenu`, and `Tray.closeMenus()`) go straight
to the service, which makes them on the bus and tells Lua as `tray` events
with `origin = "scene"`. The lock's scenes read a `Tray` with no items.
[ricing.md](ricing.md#tray) has a bar's tray with its menu, and the Lua side.

**Media, live** (#379). `Media` is what Solium follows of the MPRIS players
on the session bus: `players`, a row model in the order they appeared,
`active` (the player the media keys reach: the one playing, else the last
that played; a facade that is never null and reads `present: false` with no
player), `available` and `positionInterval`. A player has `id`, `windows` (the
ids of its windows, as `Windows` has them), `service`,
`identity`, `desktopEntry`, `icon`, `status`, `playing`, `active`, `title`,
`artist`, `album`, `art` (`image://solium/media/<id>/<revision>`: a local
file or `data:` URI the player named, read, decoded and capped by Solium),
`artUrl` (a network address, handed over as the player named it: Solium
fetches nothing), `trackId`, `length` and `position` in seconds (`position`
worked out on the compositor's clock from where the player last said it was,
the rate and the time since, and told to bindings every `positionInterval`
ms while it plays), `rate`, `volume`, `shuffle`, `loopStatus` and the `can*`
flags. Its calls (`playPause`, `play`, `pause`, `next`, `previous`,
`seek(offset)`, `setPosition(position)`, `setVolume(v)`) go straight to the
service, which makes them on the bus. The lock's scenes read a `Media` with
no players. [ricing.md](ricing.md#now-playing) has a now-playing card and
the Lua side.

**The machine's own services, live** (#167, #69). Six singletons for what a
shell's quick settings show. Each has `available`, false on a machine without
the service and while it is not running; one that starts, stops or restarts is
followed. Each has a signal `failed(action, error)` for what the service
refused. **None is followed until a scene or Lua reads it**, and none is
polled: a shell that shows no battery opens no connection for one. All of it
runs on threads of its own, and a service that takes half a minute over a
pairing holds up no frame.
A configuration's own `Network.qml` or `Session.qml` beside a scene is still
what that name means there.

- `Network` (NetworkManager): `state`, `online`, `connectivity`, `kind`,
  `name`, `signal`, `hasWifi`, `wifi`, `wifiBlocked`, `wired`, `airplane`,
  `scanning`, `asking`, and the row models `devices`, `accessPoints` (one row
  a network, by its strongest access point) and `vpns`. `scan()`,
  `connect(id)`, `connectHidden(ssid, secured)`, `answer()`, `cancel()`,
  `disconnect(id)`, `forget(id)`, `setWifi(on)`, `setAirplane(on)` and
  `setVpn(id, on)`.
- `Bluetooth` (BlueZ): `name`, `powered`, `discovering`, `discoverable`,
  `connected` (how many), `asking`, and `devices` with `name`, `icon`,
  `paired`, `trusted`, `connected`, `near`, `busy` and `battery`.
  `setPowered(on)`, `setDiscovering(on)`, `setDiscoverable(on)`,
  `answer(value)`, `cancel()`, and a device's `connect()`, `disconnect()`,
  `pair()`, `remove()` and `setTrusted(on)`.
- `Power` (UPower and power-profiles-daemon; either is enough): `onBattery`,
  `hasBattery`, `level` from 0 to 1, `state`, `charging`, `timeToFull` and
  `timeToEmpty` in seconds, `hasLid`, `lidClosed`, `profile`, `profiles`,
  `degraded`, and `batteries`, the machine's own first and then its
  peripherals'. `setProfile(name)`.
- `Brightness` (the kernel's backlight, set through logind): `level`, and
  `panels`. `set(level)` and `adjust(by)`. An animation may call `set` every
  frame: only the newest level is sent when the last one is done. It never
  goes all the way to dark.
- `Session` (logind): `canSuspend`, `canHibernate`, `canRestart`,
  `canPowerOff`, `canLogOut`, and `inhibitors`, who keeps the machine from
  sleeping or going down. `suspend()`, `hibernate()`, `restart()`,
  `powerOff()` and `logOut()`.
- `NightLight` (Solium's own): `on`, `byHand`, `scheduled`, `temperature`,
  `day`, `now`, `from`, `to`, and `others`, the monitors a program such as
  gammastep holds. `setOn(on)`, `followSchedule()`, `setTemperature(kelvins)`.
  `available` is false where no monitor has a gamma table: a nested run, a
  virtual monitor.
- `Sensors` (iio-sensor-proxy, and the kernel's own files): `orientation`
  (`normal`, `left-up`, `right-up` or `bottom-up`, the edge that is at the
  top), `light` in `lightUnit` and `near`, each `null` with no such sensor; and
  how it leans, `tiltX`, `tiltY` and `tiltZ` from -1 to 1, with `acceleration`
  and `rotation` as `{ x, y, z }`, when `sensors.motion_hz` gives it a rate
  (`moving`). The axes are the screen's own: `tiltX` is 1 with its right edge
  down, `tiltY` with its bottom one.

**A network's password never reaches the scene.** A new network puts up
`Network.asking` (`ssid`, and `wrong` after a wrong one), and the scene shows
a `SecretField`, as a lock scene does. While something asks, the keys typed
into a scene that holds the keyboard and has one go past it into Solium, which
tells the field how many there are; Return, or `Network.answer()`, sends them
to NetworkManager, and Escape clears them
(`input::tests::a_network_password_is_typed_past_the_scene`). A Bluetooth
question (`Bluetooth.asking`: `question` is `pin`, `passkey`, `confirm`,
`authorize`, or `show` for a code to type on the device) is a scene's own to
draw and `Bluetooth.answer(value)`.

The lock's scenes read whether there is a network, the battery, the
brightness and what the machine may do, and no name: no network's, no device's
and no inhibitor's (`Power.batteries`, which may be a phone's, is empty there); and an action on a network or a device, or logging out, is
refused there as `locked`
(`lock_auth::tests::a_lock_scene_reads_no_network_no_device_and_no_inhibitor`).
[ricing.md](ricing.md#the-machine) has the Lua side and the night light's
hours.

A scene asks the compositor to do something about one entry the same way it
asks anything else, `Solium.send(action, data)`, answered by `lua/actions.lua`
forwarding to `sol.act` (the `folder` service alongside `windows`,
`workspaces` and `apps`): `folder.open { uri }` runs it -- a regular file
through the default application for its MIME type (the freedesktop
`mimeapps.list`/`mimeinfo.cache` convention, `crate::folder::default_app_id`),
a `.desktop` launcher through its own `Exec=` once trusted -- launched the
same way `apps.launch` launches, through `crate::apps::launch_argv` and the
same `Command::Spawn`, so it gets the same clean environment and loading
window. `folder.trust { uri }` marks a launcher trusted, durably, so it will
run: tried first, `gio set <file> metadata::trusted true` itself answers
"not supported" on this machine (GIO's `metadata::` namespace needs the gvfs
metadata daemon, which nothing here can assume is running), so trust is kept
the simplest durable way this repo already has instead -- a plain file of
trusted absolute paths under `$XDG_DATA_HOME/solium/desktop-trust`
(`crate::folder::Trust`), the same `fs::write` shape `session.rs` and
`launch.rs` already use for small state. It predates `sol.store` (#473),
which now gives Lua the same durability. `done`'s `reason` here adds `"unknown-file"` (no such
entry), `"no-handler"` (no default application for the MIME type) and
`"untrusted"` (an un-trusted launcher) to the vocabulary above -- not yet
listed there, the same gap `apps.launch`'s own `"unknown-app"` already left.

What is cut from this version: a subdirectory is one `isDir` row, not walked
(a folder window is a scene's own concern, not here yet); MIME detection is
`/usr/share/mime/globs2`'s extension table, by hand, with no content
sniffing; hidden follows only the leading-dot convention, not a `.hidden`
list; `folder.open_with` (quick search as an app picker) and a durable,
position-aware store, which `sol.store` (#473) can now hold, are both `Later`
(`crates/solium/src/folder.rs`'s own module doc has the rest).

**The keyboard, live.** `Keyboard`, written unqualified like `Theme`, is the
keyboard every scene reads, a window's frame as much as a shell: `layout`
(the live layout's index into `layouts`, from 0), `layoutName` (`"Russian"`),
`layoutShort` (`"RU"`, the short name xkb's own rules give it), `layouts`
(every layout's name, in order, as `layoutName` spells each), `caps` and
`num`, each notifying as it changes, and `changed(what)` once in each frame in
which the layout, Caps Lock or Num Lock really changed, `what` being
`"layout"`, `"caps"` or `"num"`, and never for ordinary typing
(`models::keyboard::tests::the_keyboard_singleton_changes_once_for_a_layout_switch_and_a_caps_toggle`).
`modifiers` is the modifiers held now, as Qt's `KeyboardModifiers`
(`Keyboard.modifiers & Qt.AltModifier`), whatever holds the keyboard, so a
window switcher opened by alt+tab reads Alt let go even when that happened
before its scene took the keyboard and heard the release; it reads `0` while
the session is locked, in every scene, so nothing on the desktop can time
Shift at the password field
(`models::keyboard::tests::the_keyboard_singleton_says_which_modifiers_are_held_and_none_while_locked`).
Before the keymap is known, `layoutName` and `layoutShort` read `""`.
It is published once a frame, beside the monitors. It has no row types of its
own, so the one name it takes in `import Solium` is `Keyboard` itself, as
`Theme` takes `Theme`. It says what the keyboard is, where
`Solium.keyboard`, above, is how an item asks for it, and a switch made while
a scene holds the keyboard is told all the same
(`keyboard_change::tests::a_switch_made_while_a_scene_holds_the_keyboard_is_told_and_the_scene_types_with_it`).
Lua hears the same changes through
`sol.on("keyboard", ...)`, but for those made at the lock screen
(`state::tests::real_client::lock_focus::a_caps_toggle_at_the_lock_screen_is_not_told_to_the_configuration`),
and reads the focused text field's caret with `sol.text_input()`, hearing it
move through `sol.on("text_input", ...)`, once a pass of the event loop at
most (`text_input::tests::text_input_is_told_when_the_caret_moves_once_a_pass`).

**Room of its own.** A surface reserves edges of its monitor whatever its
size. Lua declares it, `reserve = { bottom = 48 }` on `sol.surface`, and the
scene can say it too, `Solium.surface.reserve.bottom: bar.hidden ? 0 : 48`,
which wins for each edge it sets
(`state::tests::real_client::reflow_on_close::hosted::a_scene_reserve_overrides_its_edge_and_reflows_the_layout_once`).
A negative value, such as `-1`, gives that edge back to the declaration
(`qml::hosted::tests::a_negative_scene_reserve_gives_the_edge_back_to_the_declaration`).
Each edge of the work area loses its layer-shell zone and every reserve on it,
added together
(`state::tests::real_client::reflow_on_close::hosted::two_surfaces_reserving_one_edge_take_both`),
and `sol.monitors()` and `Solium.monitor.area` are what is left
(`state::tests::real_client::reflow_on_close::hosted::a_declared_reserve_takes_its_edge_out_of_the_work_area`).
The reserving surface itself still covers its whole monitor
(`state::tests::real_client::reflow_on_close::hosted::a_reserving_surface_is_drawn_across_the_whole_monitor`),
so quick settings, a popup or a morph can grow out of a bar over the windows
without changing the reserve, and no window moves when it opens
(`state::tests::real_client::reflow_on_close::hosted::a_panel_growing_out_of_the_bar_moves_no_window`,
`qml::hosted::tests::a_panel_grown_out_of_the_bar_leaves_the_reserve_as_it_was`).
When the reserve does change, the layout runs once, in the dispatch that
changed it, and the windows glide into the new work area with the layout's
own motion from that instant, on the compositor's clock, which is the clock
the bar's animation runs on too
(`state::tests::real_client::reflow_on_close::hosted::a_reserve_the_scene_changes_at_a_press_reflows_the_tiled_windows_once_from_that_instant`,
`state::tests::real_client::reflow_on_close::hosted::a_reserve_declared_again_or_taken_away_reflows_the_windows_once_each`),
and that includes a change a `sol.on("surface", ...)` handler makes, which
re-flows the windows at the click that sent the action
(`state::tests::real_client::a_reserve_an_action_handler_changes_reflows_the_windows_in_the_clicks_dispatch`).
So bind it to where the bar is going, never to an animated value. A change
the scene makes on its own, from a `Timer`, is read after the frame it was
made in
(`state::tests::real_client::reflow_on_close::hosted::a_reserve_a_scene_changes_on_its_own_is_read_after_the_frame`).

**A way back to the configuration.** `Solium.send("windows.focus", { id:
model.id })` sends a named action with data, an object, a value or nothing
(`qml::hosted::tests::solium_send_queues_every_action_with_its_data_in_order`).
Lua hears it as `sol.on("surface", function(surface, action, data) ... end)`,
with the surface's name and the data as a table, a value or `nil`, in a
dispatch after the one that sent it, every action in the order sent, and
decides
(`script::tests::a_surface_action_reaches_lua_with_its_data`,
`script::tests::an_action_with_no_data_reaches_lua_as_nil`,
`state::tests::real_client::reflow_on_close::hosted::two_actions_from_one_frame_both_reach_lua_in_order`).
The shipped `lua/actions.lua` sends the vocabulary on to `sol.act`, the
compositor's one entry point for its verbs: `windows.focus`, `windows.close`,
`windows.fullscreen`, `windows.maximize`, `windows.minimize` and
`windows.unminimize`, each with `{ id = <window id> }`
(`state::tests::real_client::reflow_on_close::hosted::windows_focus_from_a_scene_focuses_the_window`,
`state::tests::real_client::reflow_on_close::minimize::sol_act_minimizes_and_unminimizes_a_window`).
`sol.act`'s data crosses as JSON, as a surface's `properties` do, nested at
most 64 deep and 65 536 values in all, a table counted once for each place it
is in: a table nested deeper or holding more, or one that contains itself, is
an error in the handler that sent it, not a crash or a stall of the compositor
(`script::tests::data_that_contains_itself_is_an_error_in_the_handler`,
`json::tests::a_table_of_more_than_65536_values_is_an_error_not_a_stall`).
`sol.act(action, data, done)` answers an attempt id, and `done(ok, reason)`
hears once whether it was done, after it was; `reason` is `"unknown-action"`,
`"unknown-window"`, `"bad-data"`, for a `windows.focus`, `windows.minimize` or
`windows.unminimize` behind the lock `"locked"`
(`state::tests::real_client::lock_focus::sol_act_minimize_behind_the_lock_is_answered_locked`),
and a window still
loading, one `sol.windows()` lists before its application has arrived, is
`"unknown-window"` to all but `windows.close`
(`script::tests::sol_act_returns_an_attempt_and_done_hears_the_outcome_once`,
`state::tests::real_client::reflow_on_close::hosted::sol_act_answers_why_it_could_not`,
`state::tests::real_client::reflow_on_close::hosted::sol_act_tells_done_once_the_window_was_asked_to_close`,
`state::tests::real_client::reflow_on_close::hosted::sol_act_on_a_window_still_loading_answers_unknown_window_but_closes_it`,
`state::tests::real_client::lock_focus::sol_act_focus_behind_the_lock_is_answered_locked`).
It is told once the whole dispatch that ran `sol.act` is applied, a
hotplug's or a reload's handlers included, and a `done` that acts again is
told again in that dispatch, 16 rounds at most, the rest at the next one
(`state::tests::real_client::reflow_on_close::hosted::done_is_told_after_every_command_of_the_batch_that_ran_its_act`,
`state::tests::real_client::reflow_on_close::hosted::a_sol_act_in_a_hotplugs_handler_hears_done_in_the_hotplugs_dispatch`,
`state::tests::real_client::reflow_on_close::hosted::a_sol_act_in_a_reloaded_configuration_hears_done_in_the_reloads_dispatch`,
`state::tests::real_client::reflow_on_close::hosted::a_done_that_acts_again_each_time_it_is_told_costs_rounds_not_the_session`).
Each `done` has the whole 100 ms handler deadline of its own, and one stopped
at it does not stop the next
(`script::tests::a_done_that_never_returns_is_stopped_and_the_next_done_still_hears_its_outcome`).
What a `done` asked for in the run that was stopped is dropped, the attempts it
started with it, so a retry that acts again and then never returns is stopped
once, not every round; and its stops are counted by function, as a listener's
are, so one stopped three times is not called again until a reload, while a
`done` written inline is a new function at each `sol.act`, and is stopped each
time rather than taken out
(`script::tests::what_a_stopped_done_asked_for_is_dropped`,
`script::tests::a_done_stopped_three_times_is_not_called_again`,
`script::tests::an_inline_done_is_stopped_each_time_and_never_taken_out`,
`state::tests::real_client::reflow_on_close::hosted::a_done_that_acts_again_and_never_returns_does_not_stall_every_dispatch`).
A `workspaces.*` action is the configuration's to answer, since the
compositor does not know what a workspace is: a file answers one with
`actions.override(name, function(data, surface) ... end)`, and until one
does, `sol.act` answers it `"unknown-action"`. An action outside the
vocabulary goes only to the listeners for its surface, as a tweak's does to
`tweaks.lua`
(`script::tests::actions_lua_routes_the_vocabulary_and_leaves_the_rest_alone`).
An override is a `surface` listener of its own, under the same 100 ms deadline
as every listener, so one stopped three times is taken out alone: every other
action is still routed, and its own goes to `sol.act` again; a later override
of the same name replaces it, and one of `nil` gives it back to `sol.act`
(`script::tests::an_override_stopped_three_times_is_taken_out_alone`,
`script::tests::a_later_override_of_the_same_name_replaces_the_earlier_one`,
`script::tests::an_override_of_nil_gives_its_action_back_to_the_compositor`).
A scene that sets a string property named `action`, as scenes did before
`Solium.send`, is heard the same way, after what it sent, with no data
(`surface::tests::queued_actions_come_first_and_the_old_action_property_last`).
Anything Lua can do — `sol.spawn`, switching workspaces, any binding — a
hosted shell can ask for this way.

## What a pointer scene is given

The pointer is a scene too, when the configuration names one:
`cursor = { scene = "~/.config/solium/cursor/Cursor.qml" }`, found as
`shell.scene` is, or `SOLIUM_QML_CURSOR` for one run. It is built in the same
engine as every other scene and is given this
([ricing.md](ricing.md#your-own-pointer) has an example):

- **Every named shape.** It is drawn for every shape a window names over its
  surface, through `cursor-shape`, and for every one the compositor asserts
  over its own chrome: the arrow over a titlebar, the resize arrows on the
  edges. No theme is asked
  (`models::pointer::tests::a_configured_scene_hears_every_named_shape`).
  An X11 window's cursor counts as named when the X server knows it by a
  standard name, `left_ptr` or `xterm` or `hand2`
  (`state::tests::real_client::x11_cursor::xwaylands_cursor_surface_is_drawn_as_the_shape_its_x_name_stands_for`).
  A window that attaches a cursor surface of its own, or hides the pointer, is
  still drawn as it asked, over its own surface
  (`cursor::tests::a_pointer_a_client_hides_stays_hidden_with_a_scene_configured`).
- **`Solium.cursor`**, published once a frame for as long as a pointer scene
  is configured, and read the same in every scene: `shape`, the shape by its
  CSS cursor name (`default`, `text`, `pointer`, `ew-resize`, and so on);
  `pressed`; `velocity`, a `point` in logical pixels a second over the last
  frame, zero once the pointer stops; `scale`, the scale of the monitor under
  the pointer; and `size`, the configured `cursor.size`
  (`models::pointer::tests::a_named_shape_reaches_solium_cursor_shape`,
  `models::pointer::tests::the_published_pointer_is_its_buttons_its_motion_its_monitor_and_its_size`).
  A pointer that moved asks for the frame after, which publishes it standing
  still, and with no pointer scene nothing is published at all
  (`models::pointer::tests::a_moving_pointer_asks_for_the_frame_that_says_it_stopped`,
  `models::pointer::tests::nothing_is_published_with_no_scene`).
- **A size of its own.** The root's `width` and `height`, up to 256 logical
  pixels a side, which the compositor reads and never writes, so a binding on
  them holds; a root that sets neither is `cursor.size` square
  (`qml::pointer::tests::a_scene_sized_by_its_root_keeps_its_own_size`).
- **A hotspot.** `Solium.cursor.hotspot` on its root is the point of its
  picture that sits on the pointer, the top-left corner by default. The
  picture is placed so that point is where every hit test asks, at every
  scale (`qml::pointer::tests::the_hotspot_the_root_sets_is_the_scenes`,
  `cursor::scene::tests::the_scene_is_drawn_at_its_own_size_with_its_hotspot_on_the_pointer`).
- **The compositor's clock.** An animation in it runs on the clock every
  other scene's does and asks for the next frame while it runs; at rest it
  asks for none
  (`cursor::scene::tests::an_animating_scene_asks_for_the_next_frame_only_while_it_animates`).
  `ShaderEffect` and `MultiEffect` draw on the GPU path
  (`dev/wirecheck`'s case 11); on the software path they draw nothing and the
  scene's plain drawing is what shows.
- **The cursor plane.** Its picture is a `Kind::Cursor` element on both
  paths, so it is offered to the hardware cursor plane, and goes there when
  its size in device pixels fits the plane (commonly 64 or 128 pixels a
  side); a larger one is composited like any other element. A picture that
  reads the backdrop would be composited whatever its size; nothing can until
  materials exist
  (`cursor::scene::tests::a_scene_with_no_material_is_a_cursor_plane_element`).
- **Only the monitors it reaches.** It is drawn on each monitor its picture
  reaches onto, both of two while it crosses the edge between them, and not
  on the others
  (`cursor::scene::tests::a_picture_is_drawn_only_on_the_outputs_it_touches`).
- **A reload that swaps it.** `super+shift+r` builds it again when the file,
  any QML in its directory or the directories under it, or `cursor.size`
  changed, as an edit anywhere in a shell does, or when it would not load
  last time; one that would not load leaves the theme and the shipped arrow
  to draw the pointer (`cursor::tests::a_reload_swaps_the_scene`).

It is not hosted on a monitor and takes no input: `Solium.monitor` is the
absent row, and `Solium.send`, `Grab` and `Solium.keyboard` do nothing in it.
It is drawn over Solium's own lock, so it reads of the session what a lock
may show and nothing more, at all times: `Monitors` and `Keyboard` read in
it, and `Windows`, `Workspaces`, `Apps`, `Folder`, a `WindowList` or
`WorkspaceList`, `Solium.status`, `Solium.groups` and `Solium.dirs` read
empty, as in a lock scene; the floor, `qml/cursor.qml`, the same
(`lock_auth::tests::the_pointer_scene_reads_only_what_a_lock_may_show`).
With no scene configured, nothing of this runs: the pointer is the theme, and
then `qml/cursor.qml`, as before
(`cursor::tests::with_no_scene_configured_the_pointer_is_drawn_as_before`).

## What a drag's scene is given

`drag.scene` names up to three scenes drawn with what an application drags
([ricing.md](ricing.md#your-own-drag)). Each is the size of the icon and
`drag.scene.margin` more on every side, so the icon is at
(`Solium.drag.margin`, `Solium.drag.margin`) in it. They are built when they
are configured and kept between drags, on the compositor's clock as a pointer
scene is, and take no input.

`Solium.drag` reads the same in every scene of the session, so a bar can show
a shelf while something is carried:

- `state`: `none` between drags, `carrying` while it is over nothing that has
  answered, `accepts`, `refuses`, and after it is let go `dropping` or
  `returning`, for as long as that is configured to play;
- `action`: `none`, `copy`, `move` or `ask`, as the two applications settled
  it;
- `mimeTypes`, the types it is offered as, and never what is in it, which the
  compositor does not read;
- `icon`, whether it has one, and `width` and `height`, the icon's size, or
  `drag.size` without one;
- `margin`, as configured;
- `velocity`, a `point` in logical pixels a second, and `progress`, 0 to 1
  through its coming or its going. These two change in every frame, and are
  told only while a `drag.scene` is configured.

It is published when it changes
(`models::drag::tests::a_drag_is_published_by_its_facts`,
`qml::drag::tests::a_published_drag_reaches_solium_drag`), not at all in a
session with no drag
(`models::drag::tests::nothing_is_published_until_there_is_a_drag`), and is
`none` while the session is locked.

## What it is not given

Said plainly, because a shell that loads is easy to mistake for one that works:

- **No input method**: a hosted field composes dead keys and sequences, and
  an IME window such as fcitx5's talks to applications only.
- **No primary selection, and no pictures on the clipboard.** What a scene
  copies and pastes is text, with `ctrl+c` and `ctrl+v`; a middle click pastes
  nothing.
- **No drag from an X11 application**, which Smithay does not give the
  compositor.

## What is still a client

Ordinary applications, over `xdg-shell`.

**And any shell that is a program of its own**, over `wlr-layer-shell`:
Waybar, a wallpaper program, a Quickshell instance started as a process, a
lock screen. They are started like any other program and need nothing from
the configuration. Their `top` layer is drawn over a hosted shell, and the
compositor reserves their exclusive zones from the work area.

### Where a client's bar goes, with more than one monitor

A layer surface names the output it wants, and the compositor honours it. That
is how a client shell puts a bar on every screen: one surface per output, each
with its own exclusive zone, each reserving from *that* monitor's work area.

A surface that names no output gets the **primary** monitor — the one
`primary = true` picks out in `monitors`, or the first if nothing does. Not the
monitor the pointer is on, which is what it briefly was: a dock connects once,
at startup, and pinning it to whichever screen the mouse happened to be over
then means it appears somewhere different depending on where the mouse was
left. That looks like the compositor placing it at random, because it is.

`sol.monitors()` gives a script the list, with `primary` and `focused` flags,
so a shell written in Lua can decide for itself which screens get a bar.

## What hosting costs, honestly

A hosted shell cannot crash independently of the compositor. A separate
process can be restarted; a QML error in the dock takes the session with it
unless the compositor is careful. So:

- Every scene is loaded defensively. A scene that fails to load is skipped and
  logged; it never stops the compositor starting.
- Scene errors are contained per surface — a broken dock must not take the
  window frames with it.
- An edit that does not parse leaves the last scene drawing.

That is the trade being made deliberately: robustness through care inside one
process, in exchange for a desktop that can actually do what the design asks
for. A shell that would rather have a separate process's robustness can have
it, as a client, and gives up the one engine to get it.

## How the rest of the desktop starts

The installed session currently uses `Lilium` as its fallback desktop identifier
and installs `lilium-portals.conf`. These are legacy integration names, not a
requirement for a Lilium desktop environment. Keep them in portal and autostart
configuration until the runtime identifiers are migrated together.


Whatever Solium loads itself starts with it and needs nothing below: its own
QML scenes, and everything `init.lua` declares. A shell that Solium loads
through its configuration is one of those, and needs none of this either.
Every other program of the desktop is a separate process, and on a systemd
machine it is started by the user's systemd, or by D-Bus when something first
asks for it. That covers a polkit authentication agent, a keyring, applets
such as `nm-applet`, a bar that is a program of its own, and the portals.

So Solium tells both where it is (#146), when it is started as the session.
The session file starts `solium-session`, which runs `solium --tty --session`.
Once its Wayland socket is up, Solium sends `WAYLAND_DISPLAY`,
`XDG_CURRENT_DESKTOP` (`Lilium`, unless the session file's `DesktopNames` set
it already) and `XDG_SESSION_TYPE=wayland` to systemd's user manager
(`SetEnvironment`) and to D-Bus activation (`UpdateActivationEnvironment`). It
sends them again with `DISPLAY` once XWayland has one. Then it starts
`solium-session.target`, which starts `graphical-session.target`, and
`solium-autostart.target`, which starts `xdg-desktop-autostart.target`.
`session.rs` has the tests, and
`the_calls_reach_systemd_and_dbus_as_their_methods` checks the calls on the
wire.

**On the way out** Solium stops `solium-session.target`, which takes the
autostart target and `graphical-session.target` with it, and unsets the
variables in systemd, so a Plasma login afterwards does not inherit a dead
socket. `graphical-session.target` goes by the target's `PropagatesStopTo=`:
it stops by itself only once nothing needs it, and the portals'
`Requisite=` on it would keep it up after the session has gone (#393). It does so on a clean exit,
and on SIGTERM (how logind ends a session), SIGINT or SIGHUP (`signals.rs`). A
Solium that cannot stop, because something inside it has stopped answering,
ends itself `session.stop_timeout` (five seconds) after the signal, or at once
when the same signal comes again half a second or more later. Neither that nor
a crash gives Solium the chance to clean up, so `solium-session` does it once
Solium has gone, if the target is still active. If Solium failed before it
started the target, while it waited up to five seconds for XWayland,
`solium-session` unsets the variables, as long as no other desktop holds
`graphical-session.target` (`dev/install-check.sh` checks each case).

Two things are left behind even so. A SIGKILL of the whole session, which
systemd sends to whatever of it is still running once its stop timeout has
passed (45 seconds on Fedora 44), takes `solium-session` with it; the next
Solium session stops any target an earlier one left running before it says
anything, `graphical-session.target` included. And under `dbus-daemon`, the D-Bus activation environment keeps the
variables, because D-Bus has no call that removes one. Fedora's `dbus-broker`
hands `UpdateActivationEnvironment` on to systemd's `SetEnvironment` (its
launcher names that method), so there the unset should clear them for D-Bus
activation too; that has still to be seen on a real session.

One Solium session runs per user at a time: `solium-session` holds a lock for
as long as its session runs, and refuses to start a second, which would take
the first one's target for a leftover and stop it.

**When Solium is not the session, it tells nobody.** `solium --tty` started by
hand, from a text console, leaves systemd and D-Bus alone: a desktop on
another VT shares them, and its display is not Solium's to replace. A nested
Solium leaves the session it runs in alone for the same reason. And a Solium
session that finds `graphical-session.target` already held by another desktop
of the same user leaves systemd and D-Bus to that desktop, and says so in the
log. Held means that a unit other than Solium's own, such as Plasma's
`plasma-workspace.target`, pulls the target in (`Requires=`, `BindsTo=`,
`Wants=` or `Upholds=`) and is up: that is how every desktop starts it, since
it refuses a manual start. A `graphical-session.target` that only its own
services keep up, which a session that ended without stopping it leaves
behind, is held by nobody, and the new session stops it and starts its own.
systemd answers this, not logind: logind cannot say which session a unit of
the user manager belongs to, and a text login on another VT is a live session
without being a desktop.

`session.systemd = false` turns all of it off. `session.autostart = false`
leaves out `solium-autostart.target`, and so XDG autostart, while
`solium-session.target` and every unit attached to it still start.
`dev/install.sh` puts both targets in `~/.config/systemd/user` and
`lilium-portals.conf` in `~/.config/xdg-desktop-portal`.

**Screen sharing** goes through the portal too. `lilium-portals.conf` gives
ScreenCast and Screenshot to `xdg-desktop-portal-wlr`, which records through
Solium's wlr-screencopy and asks `slurp` which screen to share, and everything
else to `xdg-desktop-portal-gtk`. Nothing pulls those in by itself: without
`xdg-desktop-portal-wlr` a browser, OBS or Vesktop finds no screen to share and
says nothing why, and without `slurp`, its default chooser, it has no way to
ask which screen to share. On Fedora:

```sh
sudo dnf install xdg-desktop-portal-wlr slurp xdg-desktop-portal-gtk
```

The Fedora package recommends all three, and `solium --check` (which
`dev/install.sh` runs) says which of them is missing, under *the portals*.

A program that should start with a Solium session can do it in one of two
ways.

**XDG autostart.** Put a `.desktop` file in `~/.config/autostart`, or in
`/etc/xdg/autostart` for every user. systemd's autostart generator turns each
into a service when `xdg-desktop-autostart.target` starts. It skips any whose
`OnlyShowIn=` does not name `Lilium`, whose `NotShowIn=` does, or that says
`X-systemd-skip=true`:

```ini
[Desktop Entry]
Type=Application
Name=Network applet
Exec=nm-applet --indicator
OnlyShowIn=Lilium;
```

**A systemd user unit.** It is tied to the graphical session, so it stops
when Solium does, and attached to `solium-session.target`, so it starts
whether autostart is on or not:

```ini
[Unit]
Description=A bar
PartOf=graphical-session.target
After=graphical-session.target

[Service]
ExecStart=/usr/bin/waybar
Restart=on-failure

[Install]
WantedBy=solium-session.target
```

Save it as `~/.config/systemd/user/bar.service` and enable it with
`systemctl --user enable bar.service`. `WantedBy=graphical-session.target`
also starts it under any other desktop that runs a systemd session, such as
Plasma or GNOME. `solium-session.target` starts it only under Solium.

**Polkit agents and keyrings start the same way, and most say which desktops
they are for.** Fedora's KDE polkit agent, for instance, ships
`/etc/xdg/autostart/polkit-kde-authentication-agent-1.desktop` with
`OnlyShowIn=KDE;` and `X-systemd-skip=true`, so autostart skips it under
Solium's current desktop identifier, and a copy of it would be skipped too. It also ships
`plasma-polkit-agent.service`, which is already
`PartOf=graphical-session.target`, so a single command starts it with every
Solium session, autostart on or off:

```sh
systemctl --user add-wants solium-session.target plasma-polkit-agent.service
```

A keyring that D-Bus starts on demand, such as KWallet's `kwalletd6`, needs no
entry: once the environment is exported, the first program that asks for a
secret starts it. The wallet `pam_kwallet` unlocked with the login password
reaches the session in one more step (#377). At login, `pam_kwallet` starts a
`ksecretd` that waits on a socket, named by `PAM_KWALLET5_LOGIN`, for the
session's environment, and `/usr/libexec/pam_kwallet_init` sends it. Plasma
runs that program itself, and marks its XDG autostart entry
`X-systemd-skip=true`, so autostart never would. A Solium session runs it as
`solium-kwallet-pam.service`, which `solium-session.target` wants: Solium adds
`PAM_KWALLET5_LOGIN` to what it sends systemd (not D-Bus activation, which
could never have it removed) when the login set it, and unsets it with the
rest. The unit starts after the display is exported, because `ksecretd` opens
its windows there, and before XDG autostart, so what that starts finds
`org.freedesktop.secrets` owned. Without the variable, or without
`pam_kwallet_init`, it does not start, and the wallet asks for its password
the first time it opens.

## Summary

| | Where it runs | How it reaches the compositor |
|---|---|---|
| Applications | Clients | `xdg-shell` |
| Window frames | Compositor's QML engine | directly |
| Loading windows, the shipped pointer | The same QML engine | directly |
| A pointer scene | The same QML engine | `cursor.scene`, through `sol.cursor_theme` |
| The wallpaper, other scripted scenes | The same QML engine | `sol.surface` from Lua |
| A hosted shell: bar, dock, launcher | The same QML engine | `shell.scene`, through `sol.surface` |
| A client shell (Waybar and the like), wallpaper programs | Clients | `wlr-layer-shell` |
| A polkit agent, a keyring, applets and other separate programs | Clients, started by systemd or D-Bus | XDG autostart, or a unit `PartOf=graphical-session.target` |
| Which monitor a bar is on | Hosted: every monitor, or the one `shell.on` names. A client: the output it names | the output argument of `zwlr_layer_shell_v1.get_layer_surface` |
| Colours and metrics | `Solium.Theme`, one singleton | imported by every scene that wants it |
| What an animation *does* | Lua script | `sol.present_from`, `sol.on("open")` |

## History: the dock that proved it

The first in-compositor dock was compositor code — `shell.rs` and `sol.dock` —
and it was taken back out, as the compiled-in bar before it had been: it made
the compositor own a design, a font stack and a layout it had no reason to,
and it hid the question of how a *replaceable* shell attaches instead of
answering it. `layer.rs` records that for the bar, and `surface.rs` for the
dock. The answer is the one above: the shell is configuration, and the
compositor hosts whatever the configuration names.

The dock was a QML scene rendered by the same host that draws the window
frames, importing the same `Solium.Theme`, reserving its own strip out of
`work_area`. The morph was the whole argument made concrete: pressing an icon
fired a `dock` event carrying **the rectangle that icon occupies**, a script
spawned the program and handed that rectangle to `sol.present_from`, and the
window grew out of it. Captured frame by frame in `docs/morph.png`, a record
of 2026-09-06 and of a dock that no longer exists — 460x208 near the dock, then
928x504, 1192x672, settled at full size about a third of a second later.

`sol.present_from` still provides rectangle-based launch presentation. Live
icon anchors and cross-scene flights/morphs remain planned. The removed
`dock.morph` setting never controlled an implemented behavior; `--check`
reports it as an unrecognised key.

None of that is reachable from a separate process. A client dock can pass a
rectangle over IPC, but by the time the window exists the two are separate
scenes and nothing holds both at once to interpolate between them. That is why
a shell is hosted here rather than run beside the compositor as a program of
its own: hosted, its icons are in the same engine as the window frames, so the
flight planned above can be a live instance of the icon's own component rather
than a fake.
