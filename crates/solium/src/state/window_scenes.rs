//! What the compositor does with a scene that is a window
//! (`crate::window_scene`): open it, give its pane its scene, hand the scene
//! what its client hears, and close it.

use smithay::backend::renderer::gles::GlesRenderer;
use smithay::input::pointer::CursorImageStatus;
use smithay::utils::{Logical, Point, Rectangle, SERIAL_COUNTER};
use smithay::wayland::shell::xdg::ToplevelSurface;

use super::{ClientState, Solium};
use crate::json::Json;
use crate::pane::{Pane, PaneId};
use crate::qml::hosted::{PointerKind, SceneTouch};
use crate::surface::ShellSurface;
use crate::window_scene::{Declared, Heard, Kept, Windowed};

impl Solium {
    /// `scene-window`: open it, or, when it is open, give its scene
    /// the properties that changed and bring it to the front.
    /// `tests::real_client::reflow_on_close::window_scenes::a_scene_is_a_window`.
    pub(crate) fn open_window_scene(&mut self, declared: Declared) {
        let bag = Json::Object(declared.properties.clone()).render();
        if let Some(window) = self.windowed.open.get_mut(&declared.name) {
            window.declared.keep = declared.keep;
            if let Some(pane) = window.pane {
                if declared.keep {
                    self.windowed
                        .returning
                        .insert(pane, window.declared.clone());
                } else {
                    self.windowed.returning.remove(&pane);
                }
            }
            // There already, and as ready as can be.
            if declared.wait {
                return;
            }
        }
        // Closed a moment ago: brought back while its client has not been asked,
        // and otherwise on its way out, and another.
        // `tests::real_client::reflow_on_close::flights::a_window_opened_again_as_it_closes_is_the_same_one`.
        let closing = self
            .windowed
            .open
            .get(&declared.name)
            .and_then(|window| self.panes.get(window.pane?))
            .filter(|pane| pane.leaving())
            .map(|pane| (pane.id(), pane.asked_at().is_some()));
        if let Some((pane, asked)) = closing {
            if asked {
                drop(self.windowed.forget(&declared.name));
            } else {
                self.give_back(pane, self.clock.now());
            }
        }
        if let Some(window) = self.windowed.open.get_mut(&declared.name) {
            window.set_title(&declared.title);
            let changed: Vec<(String, Json)> = declared
                .properties
                .iter()
                .filter(|(key, value)| window.declared.properties.get(*key) != Some(value))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            window.declared.properties = declared.properties;
            window.declared.morph = declared.morph;
            let pane = window.pane;
            if let Some(scene) = window.scene.as_deref_mut() {
                scene.set_properties(&bag, &changed);
            }
            if let Some(pane) = pane {
                if let Some(scene) = self.panes.get_mut(pane).and_then(Pane::scene_mut) {
                    scene.set_properties(&bag, &changed);
                }
                if let Some(window) = self.panes.get(pane).and_then(Pane::client).cloned() {
                    self.focus_window(
                        &window,
                        SERIAL_COUNTER.next_serial(),
                        crate::script::FocusSource::Script,
                    );
                }
            }
            self.redraw = true;
            return;
        }
        let scene = match self.ready_scene(&declared, &bag) {
            Ok(scene) => scene,
            Err(err) => {
                tracing::error!(?err, window = declared.name, "that window would not load");
                return;
            }
        };
        let name = declared.name.clone();
        if declared.wait {
            if let Some((scene, fresh)) = scene {
                self.windowed.kept.insert(
                    name,
                    Kept {
                        scene,
                        file: declared.scene,
                        size: declared.size,
                        properties: declared.properties,
                        fresh,
                    },
                );
                self.redraw = true;
            }
            return;
        }
        let scene = scene.map(|(scene, _)| scene);
        match Windowed::open(self, declared, scene) {
            Ok(window) => {
                self.windowed.open.insert(name, window);
                self.redraw = true;
            }
            Err(err) => tracing::error!(?err, window = name, "that window would not open"),
        }
    }

    /// The scene of a window about to open, and whether it was never drawn:
    /// the one that waits for it, or a new one.
    /// `tests::real_client::reflow_on_close::window_scenes::a_kept_scene_is_the_one_that_opens_again`.
    fn ready_scene(
        &mut self,
        declared: &Declared,
        bag: &str,
    ) -> anyhow::Result<Option<(Box<ShellSurface>, bool)>> {
        if let Some(mut kept) = self.windowed.kept.remove(&declared.name)
            && kept.file == declared.scene
        {
            let changed: Vec<(String, Json)> = declared
                .properties
                .iter()
                .filter(|(key, value)| kept.properties.get(*key) != Some(value))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            kept.scene.set_properties(bag, &changed);
            return Ok(Some((kept.scene, kept.fresh || kept.size != declared.size)));
        }
        if !crate::scripted::builds_here() {
            return Ok(None);
        }
        let monitor = self
            .active_output()
            .map(|output| output.name())
            .unwrap_or_default();
        let mut scene = ShellSurface::hosted(declared.scene.clone(), bag, &monitor)?;
        scene.set_way(1.0, false);
        Ok(Some((Box::new(scene), true)))
    }

    /// The scenes of the windows that have gone, kept where they were asked
    /// to be.
    pub(super) fn keep_scenes(&mut self) {
        for (pane, mut scene) in self.panes.take_scenes() {
            let Some(declared) = self.windowed.returning.remove(&pane) else {
                continue;
            };
            // Opened again while the last was on its way out: that one is it.
            if self.windowed.open.contains_key(&declared.name)
                || self.windowed.kept.contains_key(&declared.name)
                || scene.failing()
            {
                continue;
            }
            scene.leave();
            scene.let_go_keyboard();
            scene.put_back();
            scene.set_way(1.0, false);
            self.windowed.kept.insert(
                declared.name,
                Kept {
                    scene,
                    file: declared.scene,
                    size: declared.size,
                    properties: declared.properties,
                    fresh: false,
                },
            );
        }
        let panes = &self.panes;
        self.windowed
            .returning
            .retain(|pane, _| panes.get(*pane).is_some());
    }

    /// Draw one scene that waits and was never drawn, before the first frame
    /// or while nothing moves, so that its window opens in the frame it is
    /// asked for.
    /// `tests::real_client::reflow_on_close::window_scenes::a_kept_scene_is_the_one_that_opens_again`.
    pub(crate) fn draw_waiting_scene(&mut self, renderer: &mut GlesRenderer) {
        if self.warm.released() && self.animating {
            return;
        }
        let scale = self
            .active_output()
            .map_or(1.0, |output| output.current_scale().fractional_scale());
        if let Some(kept) = self.windowed.kept.values_mut().find(|kept| kept.fresh) {
            drop(kept.scene.picture(renderer, kept.size, scale));
            kept.fresh = false;
            self.redraw = true;
            // And what its way out of an item is drawn with, which the first
            // flight would compile in the frame it begins in.
            let _ = (self.programs.warp(renderer), self.programs.body(renderer));
        }
    }

    /// `scene-window-gone`: close it, as a press on its frame's button
    /// does.
    pub(crate) fn close_window_scene(&mut self, name: &str) {
        match self.windowed.open.get(name).map(|window| window.pane) {
            Some(Some(pane)) => self.close_pane(pane),
            // Not there yet, and never to be.
            Some(None) => drop(self.windowed.forget(name)),
            None => {}
        }
    }

    /// A new window, in `pane`: if it is one of ours, its scene is what it
    /// draws.
    pub(super) fn host_scene(&mut self, surface: &ToplevelSurface, pane: u64) {
        use smithay::reexports::wayland_server::Resource as _;
        let Some(name) = surface.wl_surface().client().and_then(|client| {
            client
                .get_data::<ClientState>()
                .and_then(|data| data.windowed.clone())
        }) else {
            return;
        };
        let (Some(window), Some(pane)) = (
            self.windowed.open.get_mut(&name),
            self.panes.by_script_id(pane).map(Pane::id),
        ) else {
            return;
        };
        window.pane = Some(pane);
        if window.declared.keep {
            self.windowed
                .returning
                .insert(pane, window.declared.clone());
        }
        if let Some(morph) = window.declared.morph.clone() {
            self.flights.name(pane, morph);
        }
        let scene = window.scene.take();
        if let Some(held) = self.panes.get_mut(pane) {
            held.host(scene);
        }
    }

    /// The pane of the window that has the keyboard, when it is a scene's.
    pub(crate) fn focused_window_scene(&self) -> Option<PaneId> {
        if self.windowed.open.is_empty() || self.hosted_keyboard.is_some() {
            return None;
        }
        let pane = self.panes.id_of(&self.focused_window()?)?;
        self.panes.get(pane).filter(|held| held.hosts())?;
        Some(pane)
    }

    /// Whether a pane drawn from its standing scene has its frame round it.
    pub(crate) fn standing_decorated(&self, pane: PaneId) -> bool {
        self.loading.decorated || self.panes.get(pane).is_some_and(Pane::hosts)
    }

    /// What every such scene sent since it was last asked, by its window's
    /// name: told as a surface's actions are.
    pub(super) fn window_scene_actions(&mut self) -> Vec<(String, String, Json)> {
        let mut asked = Vec::new();
        for (name, window) in &self.windowed.open {
            if let Some(scene) = window
                .pane
                .and_then(|pane| self.panes.get_mut(pane))
                .and_then(Pane::scene_mut)
            {
                for (action, data) in scene.take_actions() {
                    asked.push((name.clone(), action, data));
                }
            }
        }
        asked
    }

    /// Read what the window `name`'s client was told, and act on it.
    pub(crate) fn pump_window_scene(&mut self, name: &str) {
        let Some(window) = self.windowed.open.get_mut(name) else {
            return;
        };
        let (heard, gone) = window.pump();
        for each in heard {
            self.tell_window_scene(name, each);
        }
        if gone {
            self.windowed.forget(name);
        }
        self.settle_scenes_once_dispatched();
    }

    /// One thing its client heard, told to the scene.
    fn tell_window_scene(&mut self, name: &str, heard: Heard) {
        let Some(window) = self.windowed.open.get_mut(name) else {
            return;
        };
        let Some(pane) = window.pane else {
            return;
        };
        let kind = match heard {
            Heard::Motion(at) => {
                window.at = at;
                PointerKind::Motion
            }
            Heard::Button { code, pressed } => {
                // A button Qt has no name for is told to no scene.
                let Some(button) = crate::qml::keys::qt_button(code) else {
                    return;
                };
                if pressed {
                    window.buttons |= button;
                    PointerKind::Press(button)
                } else {
                    window.buttons &= !button;
                    PointerKind::Release(button)
                }
            }
            Heard::Wheel { angle, pixels } => PointerKind::Wheel { angle, pixels },
            Heard::Left => {
                if let Some(scene) = self.panes.get_mut(pane).and_then(Pane::scene_mut) {
                    scene.leave();
                }
                self.redraw = true;
                return;
            }
            Heard::Touch { kind, slot, at } => {
                let time = u64::try_from(self.clock.now().as_millis()).unwrap_or(u64::MAX);
                if let Some(scene) = self.panes.get_mut(pane).and_then(Pane::scene_mut) {
                    scene.touch(whole(), at, &SceneTouch { kind, slot, time });
                }
                self.redraw = true;
                return;
            }
        };
        let (at, buttons) = (window.at, window.buttons);
        let mut event = crate::input::scene_event(self, kind);
        event.buttons = buttons;
        let Some(scene) = self.panes.get_mut(pane).and_then(Pane::scene_mut) else {
            return;
        };
        scene.pointer(whole(), at, &event);
        let shape = scene.cursor();
        self.pointer
            .show(CursorImageStatus::Named(shape.unwrap_or_default()));
        self.redraw = true;
    }
}

/// A scene told of a point in its own coordinates.
fn whole() -> Rectangle<i32, Logical> {
    Rectangle::new(Point::default(), (1, 1).into())
}
