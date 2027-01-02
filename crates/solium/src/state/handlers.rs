//! The smithay protocol handlers kept with the state -- every `*Handler` impl for `Solium` but
//! idle inhibit's, the session lock's and XWayland's -- with their `delegate_*!` lines and those
//! of viewporter, presentation, relative pointer, cursor shape and the XWayland shell;
//! `compositor_dispatch`; and the helpers they call: popup placement and grabs, the layer and
//! popup configures, validating a move's start, `goes_with` and `decorate`.

use super::*;
use smithay::{
    reexports::wayland_server::protocol::wl_data_device_manager::DndAction,
    wayland::selection::data_device::default_action_chooser,
};

impl CompositorHandler for Solium {
    fn new_surface(&mut self, surface: &WlSurface) {
        self.explicit_sync.surface(surface);
        crate::fifo::surface(surface);
    }

    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        if let Some(state) = client.get_data::<smithay::xwayland::XWaylandClientData>() {
            return &state.compositor_state;
        }
        match client.get_data::<ClientState>() {
            Some(state) => &state.compositor_state,
            // Smithay only calls this for clients we created with ClientState,
            // so this is unreachable in practice -- but panicking here would
            // take the session down, so leak a default instead.
            None => Box::leak(Box::new(CompositorClientState::default())),
        }
    }

    fn commit(&mut self, surface: &WlSurface) {
        // When, for which refresh may clear the fifo barrier it sets (#76).
        crate::fifo::applied(surface);
        // Before the buffer is taken below: whether this commit gives a new
        // one to a surface a window that went is still drawn from.
        self.let_go_of_reused(surface);
        // And whether it is a frame from a client that was asked to close.
        self.note_redraw_after_close(surface);
        // Imports the client's attached buffer into renderer-visible state.
        // Without it every surface is silently empty: the window maps, the
        // client draws, and the compositor renders nothing.
        crate::explicit_sync::before_import(self, surface);
        on_commit_buffer_handler::<Self>(surface);
        // A drag's icon: where its client moved it, and its size now.
        self.drag_committed(surface);

        // A client committing is the screen changing. Nothing else says so --
        // and on the hardware, where drawing waits to be asked, nothing else
        // was asking: a terminal's own output only reached the screen when
        // some unrelated thing happened to want a frame. Which frame it is
        // and how much of it changed are the damage tracker's business; that
        // it changed at all is this.
        self.redraw = true;

        // What scale and rotation a surface should draw itself at, for clients
        // that never bind `wp_fractional_scale_v1`. That protocol is answered
        // too — see `new_fractional_scale` — but it is the newer one, and a
        // client that only knows `wl_surface.preferred_buffer_scale` would
        // otherwise draw at 1x on a 2x screen and be scaled up.
        if let Some(output) = self.output_for_surface(surface) {
            let mut scale = output.current_scale().integer_scale();
            // Seen near in three dimensions, more than its monitor's
            // (`effects.detail`).
            if self.effect_settings.detail.is_some() {
                #[expect(clippy::cast_possible_truncation, reason = "a monitor's scale")]
                let near = self.fractional_scale_for(surface).ceil() as i32;
                scale = scale.max(near);
            }
            let transform = output.current_transform();
            with_states(surface, |states| {
                smithay::wayland::compositor::send_surface_state(surface, states, scale, transform);
            });
        }

        // Sub-surfaces commit through their root; only the root needs handling.
        if !is_sync_subsurface(surface) {
            let mut root = surface.clone();
            while let Some(parent) = get_parent(&root) {
                root = parent;
            }
            if let Some(window) = self.window_for(&root) {
                window.on_commit();
                // This may be the answer a placement, or a fullscreen
                // change, holds the window for: weighed now, so a client
                // that has answered is drawn as it answered from this
                // commit, as a window nothing holds is.
                self.settle_answer_of(&window);
                // Ahead of the first show, so that a window launched with
                // `spawn` whose first limits come with its first frame is
                // still one that has not been shown when the layouts hear of
                // them -- which is when `tiling.lua` may place it again. For
                // a window its application opened, the show is its `open`, and
                // this records the limits for that `open` to carry rather than
                // telling anyone. See `Solium::notice_limits`, and
                // `real_client::client_sizes::a_launched_window_whose_minimum_does_not_fit_goes_where_overflow_says`
                // and `a_window_that_opens_with_a_minimum_hears_it_once`.
                self.notice_limits(&window);
                // Before the show, so that a window that cannot fill the
                // launch it arrived in is shown on its own (#295).
                self.stand_aside(&window);
                self.show_if_new(&window);
            }
        }
        self.popups.commit(surface);
        // After `popups.commit`, which is what moves a popup from the unmapped
        // list into its tree on its first commit. Ordering is not load-bearing
        // — `find_popup` searches both lists — but the configure answers the
        // commit that has just been applied, so it reads in the right order.
        self.configure_popup(surface);
        self.configure_layer(surface);
    }

    /// A surface is going.
    ///
    /// Two kinds need anything doing. The lock screen's: see
    /// `Solium::lock_surface_destroyed`. And a window's own surface -- the root
    /// of a pane's client -- which is how a client that crashed, was killed or
    /// disconnected is first heard of: its objects are destroyed in id order,
    /// and a `wl_surface` is usually older than the toplevel made from it.
    /// smithay calls this before it unlinks the surface from its tree or runs
    /// the hook that drops what the renderer imported for it, so the window's
    /// picture is still here to take (#126). See `crate::remains`.
    ///
    /// **Or one of that window's subsurfaces, for a client that has gone**
    /// (#126's review). Ids are recycled, so a subsurface's `wl_surface` can
    /// be older than the window's own, and then it is destroyed first -- and
    /// unlinked, and its pixels dropped, before the window's surface is heard
    /// of, so the picture taken there had no page or video in it.
    /// `a_client_that_disconnects_keeps_a_subsurface_older_than_its_window`.
    ///
    /// **A client that has gone is told apart from a live one by the
    /// surface's parent, never by the surface going** (#126's second review).
    /// Solium runs on libwayland (`use_system_lib`), where wayland-backend's
    /// `resource_destructor` marks an object dead before smithay calls this,
    /// and a dead object has no client: the surface going answers `None`
    /// whether its client is alive or not, and asking it ended a live window
    /// whose client destroyed a subsurface's `wl_surface` before its
    /// `wl_subsurface`. The parent is still linked -- smithay orphans a
    /// surface's children as it goes -- and it answers `None` exactly when
    /// its client is going: `wl_client_destroy` fires the client's destroy
    /// signal before it destroys any of the client's objects, and that
    /// unhooks the listener wayland-backend finds a client by from any object
    /// of it. `a_live_client_destroying_a_subsurfaces_surface_first_keeps_its_window`
    /// and `a_client_that_disconnects_keeps_a_subsurface_older_than_its_window`.
    ///
    /// A `wl_subsurface` going asks the same, of its surface: see
    /// [`Solium::goes_with`].
    fn destroyed(&mut self, surface: &WlSurface) {
        self.lock_surface_destroyed(surface);
        self.goes_with(surface);
    }
}

impl Solium {
    /// The window `surface` is part of goes now, if `surface` is that
    /// window's own or its client is going: what
    /// [`CompositorHandler::destroyed`] does for a surface, whose doc says
    /// how a client going is told from a live one.
    ///
    /// **And what a `wl_subsurface` going does for its surface** (#126's
    /// second review), since smithay's destructor for that object unlinks the
    /// subsurface from its window and resets where it was, and tells the
    /// compositor nothing. On a disconnect, one older than the window's
    /// surface and than its own went first, so no surface of the window was
    /// heard going until the page or the video had left it. The
    /// `Dispatch<WlSubsurface, _>` below asks this before smithay's
    /// destructor runs. `a_client_that_disconnects_keeps_a_subsurface_whose_wl_subsurface_is_older`.
    fn goes_with(&mut self, surface: &WlSurface) {
        let mut root = surface.clone();
        if get_parent(surface).is_some_and(|parent| parent.client().is_none()) {
            while let Some(parent) = get_parent(&root) {
                root = parent;
            }
        }
        let going = self
            .panes
            .iter()
            .find(|pane| {
                pane.client()
                    .and_then(Window::wl_surface)
                    .is_some_and(|own| *own == root)
            })
            .map(Pane::id);
        if let Some(pane) = going {
            self.depart(pane);
        }
    }
}

impl Solium {
    /// Send a layer surface its first configure, so it can draw.
    ///
    /// The protocol says the initial configure goes out in response to the
    /// surface's first commit, and Smithay is deliberate about not sending it
    /// from `arrange` — a client is allowed to set its size *before*
    /// committing, and a configure sent earlier would carry the wrong one.
    /// That leaves it to the compositor, and nothing here was doing it.
    ///
    /// So a bar mapped, took its exclusive zone, and was never told what size
    /// to be — and a client may not attach a buffer until it has been
    /// configured once. Every layer surface was invisible, which means the
    /// claim in `layer.rs` that any existing panel works was untrue for the
    /// whole time it has been written down. Found by `wl-probe` anchoring one
    /// and waiting, which is the entire reason that program exists.
    fn configure_layer(&mut self, surface: &WlSurface) {
        let outputs: Vec<Output> = self.space.outputs().cloned().collect();
        for output in outputs {
            let map = layer_map_for_output(&output);
            let Some(layer) = map
                .layers()
                .find(|layer| layer.layer_surface().wl_surface() == surface)
                .cloned()
            else {
                continue;
            };
            // The map is dropped before arranging: `arrange` takes it again,
            // and the lock is not reentrant.
            drop(map);
            let sent = with_states(surface, |states| {
                states
                    .data_map
                    .get::<LayerSurfaceData>()
                    .and_then(|data| data.lock().ok())
                    .is_some_and(|attributes| attributes.initial_configure_sent)
            });
            if !sent {
                // Arranged first, so the size it is told is the one it will
                // actually be given rather than a guess to be corrected.
                layer::arrange(&output);
                layer.layer_surface().send_configure();
                self.relayout_for_layers();
            }
            self.settle_focus();
            return;
        }
    }

    /// A layer surface changed the room windows get, so the layout is re-run.
    fn relayout_for_layers(&mut self) {
        self.trigger_relayout();
        self.redraw = true;
    }
}

impl BufferHandler for Solium {
    fn buffer_destroyed(
        &mut self,
        _buffer: &smithay::reexports::wayland_server::protocol::wl_buffer::WlBuffer,
    ) {
    }
}

impl ShmHandler for Solium {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

impl XdgShellHandler for Solium {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn client_pong(&mut self, client: smithay::wayland::shell::xdg::ShellClient) {
        self.close_read(&client);
    }

    fn new_toplevel(&mut self, surface: smithay::wayland::shell::xdg::ToplevelSurface) {
        // Activated from its first configure, since a new window is given the
        // keyboard at its first frame; one that is not is told so then.
        self.opens_activated(&surface);

        // Every commit of the window passes a round first: one answering a
        // size a layout's drag told it together with its neighbours is held
        // back until they have answered too. See `state::round`.
        smithay::wayland::compositor::add_pre_commit_hook::<Self, _>(
            surface.wl_surface(),
            |state, _display, surface| state.round_commit(surface),
        );

        let window = Window::new_wayland_window(surface.clone());
        self.map_stacked(window.clone(), (0, 0), false);
        // On the same line as the map, so nothing can observe a mapped window
        // that has no pane -- `trigger_open` is about to ask for its id.
        let pane = self.adopt_or_open(window);
        self.host_scene(&surface, pane);
        // A client may not attach a buffer until it has been configured once.
        // After the adoption, which configures a window arriving in a
        // launch's pane with the pane's size: that is then its first
        // configure, and the client never hears one without a size first
        // and draws a frame at a size of its own (#295).
        if !surface.is_initial_configure_sent() {
            surface.send_configure();
        }

        // No keyboard yet. It is given at the window's first frame, once a
        // layout has said where the window goes: see `offer_keyboard`.
    }

    /// A rule in `frames` can name the application, and a client names
    /// itself after its first configure -- GTK does -- so the frame is
    /// decided again when it does (#462).
    fn app_id_changed(&mut self, surface: ToplevelSurface) {
        self.decide_frame(&surface);
        self.refresh_inhibitors();
        if let Some(window) = self.window_for(surface.wl_surface()) {
            self.tell_renamed(&window);
        }
    }

    /// A window's title changed: told to a window manager that listens for
    /// it, with the window's row.
    /// `tests::real_client::fullscreen_glides::a_window_manager_that_listens_is_told_a_windows_new_title`.
    fn title_changed(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.window_for(surface.wl_surface()) {
            self.tell_renamed(&window);
        }
    }

    /// Which configure a toplevel has acknowledged, remembered for the commit
    /// that follows it: a round holds back the commit that answers its own.
    /// See `state::round`.
    fn ack_configure(
        &mut self,
        surface: WlSurface,
        configure: smithay::wayland::shell::xdg::Configure,
    ) {
        if let smithay::wayland::shell::xdg::Configure::Toplevel(configure) = configure {
            super::round::note_acked(&surface, configure.serial);
        }
    }

    /// `xdg_toplevel.set_parent` — a window saying which window it belongs to.
    ///
    /// Re-run the layout, for the same reason `modal_changed` does: a modal
    /// dialog is centred on its parent, so the answer to "where does it go"
    /// just changed. It matters more than it looks, because the order is not
    /// the one you would guess. GTK4 creates the toplevel, maps it, and calls
    /// `set_parent` and `set_modal` in whichever order the widget tree settles
    /// in -- so a dialog can easily be laid out once while its parent is still
    /// `Parentage::None`, land in the middle of the screen, and never move
    /// again. Without this, that is the last word.
    ///
    /// Cheap enough not to need a guard: the layout runs off a snapshot, and a
    /// window whose place has not changed is placed where it already is.
    fn parent_changed(&mut self, surface: ToplevelSurface) {
        // **The moment a client says which window its new one is about**, which
        // is the evidence `Solium::refused_with_a_dialog` acts on. Hooked here
        // rather than at the child's first commit because this fires whichever
        // order the client chooses: a toolkit that calls `set_parent` during
        // window setup and one that calls it after mapping both arrive here,
        // and only one of them has committed a buffer by now.
        if let Some(window) = self.window_for(surface.wl_surface()) {
            self.refused_with_a_dialog(&window);
        }
        self.trigger_relayout();
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        // The orderly way out: `exit`, `Ctrl+D`, an application's own Quit.
        // The client destroys its toplevel before its surface, so the surface
        // tree and what the renderer imported for it are all still here, and
        // the window fades out from its last picture (#126). See
        // `Self::depart`, and `crate::remains` for why the picture is there.
        //
        // Bound before the call, so the borrow of `space` ends here rather
        // than lasting across it. Not found for a window whose surface went
        // first -- a client that disconnected -- because `destroyed` below has
        // already taken it out of the space.
        let going = self
            .space
            .elements()
            .find(|window| window.toplevel().is_some_and(|top| *top == surface))
            .cloned();
        if let Some(pane) = going.as_ref().and_then(|window| self.panes.id_of(window)) {
            self.depart(pane);
        }
    }

    /// A menu has gone. If it was the last of the chain `popup_grab` holds,
    /// that grab is over and is let go of here.
    ///
    /// Nothing else ever cleared it. A menu that closed normally stayed
    /// recorded as "the chain holding the seat's grabs", keeping its window's
    /// surface with it, until the next menu replaced it or the next lock
    /// dismissed a chain that had ended long before -- which is harmless today
    /// only because dismissing an ended chain does nothing, and is not what
    /// the field says it is. `has_ended` reads the chain as live until the
    /// popup manager has tidied the dead popup out of it, which is what the
    /// `cleanup` first is for: the same call both backends make every frame.
    fn popup_destroyed(&mut self, _surface: PopupSurface) {
        self.popups.cleanup();
        if self.popup_grab.as_ref().is_some_and(PopupGrab::has_ended) {
            self.popup_grab = None;
        }
    }

    /// A client is opening a menu, a tooltip or a combo-box list.
    ///
    /// The positioner is the client's entire description of *where*: an anchor
    /// rectangle in its parent's coordinates, an edge of that rectangle to
    /// hang from, a direction to hang in, and — the part this handler exists
    /// for — the set of adjustments it permits us to make if the result would
    /// not fit on the screen. Until #100 the argument was named `_positioner`
    /// and dropped, which left Smithay's own initial geometry standing: the
    /// raw `get_geometry()` set in `xdg_surface::GetPopup`, which honours the
    /// anchor and the gravity and nothing else. A menu opened near an edge was
    /// drawn partly off the screen, and the part that was missing was the part
    /// with the entries in it.
    ///
    /// Placed before the popup is tracked so that the first geometry the popup
    /// tree — and therefore the renderer — ever reads is the constrained one;
    /// there is no frame in which the wrong position is on screen.
    fn new_popup(&mut self, surface: PopupSurface, positioner: PositionerState) {
        self.place_popup(&surface, positioner);
        // Tracking failure here is not fatal: the popup simply will not be
        // positioned, which is better than ending the session.
        if let Err(err) = self.popups.track_popup(surface.into()) {
            tracing::warn!(?err, "failed to track popup");
        }
    }

    /// `xdg_popup.grab` — a client asking that a menu own input until it is
    /// dismissed.
    ///
    /// This is what makes a menu behave like a menu. The client asks for the
    /// grab; in return the compositor promises three things, none of which
    /// this did while it was an empty stub: a press anywhere outside the
    /// popup's own client dismisses the whole chain rather than reaching what
    /// it landed on, keyboard focus follows the chain so arrow keys and Escape
    /// go to the menu instead of the document behind it, and when the chain
    /// ends both are handed back to the surface the menu came from. Firefox
    /// asks for this for every context menu, so without it a menu opened and
    /// then could not be closed, dismissed or driven.
    ///
    /// **What releases it, because a grab that is never released leaves a
    /// session in which nothing can be clicked.** There are three exits and
    /// all of them are Smithay's, which is the argument for using its grabs
    /// rather than writing our own:
    ///
    /// * A press outside the grabbing client. `PopupPointerGrab::button`
    ///   compares the client of the surface under the pointer with the client
    ///   of the current grab, dismisses every popup in the chain, and calls
    ///   `handle.unset_grab`. Unsetting a pointer grab runs its `unset`, and
    ///   `PopupPointerGrab::unset` is what takes the keyboard grab off too —
    ///   so the click that closes the menu releases both devices.
    /// * The client destroying the popup. `PopupGrab::has_ended` then answers
    ///   true, and the next pointer motion or key press through either grab
    ///   unsets it. Motion arrives constantly whenever the pointer is in use,
    ///   and `popups.cleanup()` runs every frame from both backends, so this
    ///   is not a path that waits on the client for anything.
    /// * The root toplevel dying. `has_ended` covers that as well: it is
    ///   `!self.root.alive() || !self.toplevel_grab.active()`.
    ///
    /// A refused grab releases nothing because it takes nothing: every early
    /// return below happens before `set_grab` is called, except the one that
    /// has already called `ungrab` to undo what `grab_popup` recorded.
    fn grab(&mut self, surface: PopupSurface, seat: WlSeat, serial: Serial) {
        let asked = seat;
        let Some(seat) = Seat::<Self>::from_resource(&asked) else {
            return;
        };
        // Another person's is theirs to do (`crate::seats`).
        if self.seat != seat {
            self.on_seat(&seat, |state| state.grab(surface, asked, serial));
            return;
        }
        let popup = PopupKind::Xdg(surface);

        // The root is computed here rather than left to `grab_popup`, and this
        // is not tidiness. `PopupManager::grab_popup` opens with
        // `assert_eq!(root.wl_surface(), find_popup_root_surface(&popup)?)` —
        // an assertion in a library we cannot annotate, in a compositor with
        // no supervisor to restart it. Deriving the focus we pass from the
        // same function it checks against is the only way to know the two
        // agree. A popup whose parent chain is already dead answers `Err` and
        // is refused here, before the assertion can be reached.
        //
        // Passing the root surface itself works because Solium's
        // `SeatHandler::KeyboardFocus` is a bare `WlSurface` — see the
        // `SeatHandler` impl. A compositor with a richer focus target would
        // have to look the window up; we do not, and that also means a menu
        // rooted in a layer surface (a bar's own menu) is grabbable on the
        // same path as one rooted in a window.
        let Ok(root) = find_popup_root_surface(&popup) else {
            tracing::debug!("refused a popup grab: the popup has no live root");
            return;
        };

        // A grab is the keyboard by another name -- see `grab_keyboard` in
        // `focus.rs` -- so it answers to the same rule, asked here because
        // this is before `grab_popup` has recorded anything that would then
        // have to be undone. A popup's root is a window or a layer surface,
        // never a lock surface, so while locked every grab stops here. Before
        // this line, a client that merely opened a menu behind the lock took
        // the keyboard from the lock screen and kept it.
        if !self.may_hold_keyboard(&root) {
            // And the client is told. The protocol's word for a denied grab is
            // a dismissed popup, and a menu left waiting on a grab that is not
            // coming would still be open when the session unlocked. Sent to
            // the popup directly: it has not been committed yet, so it is in
            // no tree that `PopupManager::dismiss_popup` could find it in.
            if let PopupKind::Xdg(surface) = &popup {
                surface.send_popup_done();
            }
            tracing::debug!("refused a popup grab: the session is locked");
            return;
        }

        // And a grab takes the keyboard from whoever has it, so a window that
        // has not got it may take it only with the user's hand (#136).
        if !self.grab_by_hand(&root, serial) {
            if let PopupKind::Xdg(surface) = &popup {
                surface.send_popup_done();
            }
            tracing::debug!(
                "refused a popup grab: its window has neither the keyboard nor a press"
            );
            return;
        }

        // A stale serial is a refusal, not a crash. `grab_popup` returns
        // `Err` for a popup that is already mapped, one whose parent was
        // dismissed, and one that is not the topmost — and posts the protocol
        // error itself where the protocol calls for one, so there is nothing
        // to do here but decline and say so.
        let mut grab = match self.popups.grab_popup(root.clone(), popup, &seat, serial) {
            Ok(grab) => grab,
            Err(err) => {
                tracing::debug!(?err, "refused a popup grab");
                return;
            }
        };

        let keyboard = seat.get_keyboard();
        let pointer = seat.get_pointer();
        // `previous_serial` is the serial of the parent popup's grab, so a
        // submenu opening inside its parent's grab is recognised as the same
        // chain rather than as a stranger trying to steal the device.
        let chain = grab.previous_serial().unwrap_or_else(|| grab.serial());

        // Both devices are tested before either is taken. Anvil checks them
        // one at a time and calls `ungrab` from the middle, which can leave a
        // keyboard grab already installed for a chain that was then dismissed;
        // it recovers on the next key, but there is no reason to enter that
        // state. The case this refuses in practice is a client asking for a
        // menu grab while one of Solium's own grabs is running — a window
        // being dragged by `MoveGrab` or resized by `ResizeGrab` — where
        // handing the pointer to a popup would abandon the drag mid-motion.
        let keyboard_free = keyboard.as_ref().is_none_or(|keyboard| {
            may_grab(
                keyboard.is_grabbed(),
                keyboard.has_grab(serial),
                keyboard.has_grab(chain),
            )
        });
        let pointer_free = pointer.as_ref().is_none_or(|pointer| {
            may_grab(
                pointer.is_grabbed(),
                pointer.has_grab(serial),
                pointer.has_grab(chain),
            )
        });
        if !(keyboard_free && pointer_free) {
            // `grab_popup` has already recorded this popup in the seat's grab
            // chain, so declining now means undoing that — otherwise the next
            // popup would be told its parent holds a grab that nothing is
            // servicing. `All` rather than `Topmost` because the chain this
            // one was appended to is being abandoned with it.
            grab.ungrab(PopupUngrabStrategy::All);
            tracing::debug!("refused a popup grab: a device is grabbed by something else");
            return;
        }

        if keyboard.is_some() {
            // Keyboard before pointer, and the order matters. Installing the
            // pointer grab runs the *previous* pointer grab's `unset`, which
            // for a parent popup's `PopupPointerGrab` tries to take the
            // keyboard grab off again. It only does so if the keyboard grab's
            // serial is the parent's, so setting ours first is what makes a
            // submenu keep the keyboard instead of handing it back to the
            // window while its menu is still open.
            //
            // `give_keyboard` moves the selection focus with the keyboard, as
            // it does everywhere, and a menu opened from an unfocused window
            // is exactly the case where the two would otherwise part company:
            // the popup would take the keyboard while the clipboard still
            // answered to whoever had it before. Both are per-client, so for
            // the ordinary case of a menu in the already-focused window this
            // changes nothing.
            let focus = grab.current_grab();
            self.give_keyboard(focus, serial);
            self.grab_keyboard(&root, PopupKeyboardGrab::new(&grab), serial);
        }
        if let Some(pointer) = pointer {
            // `Focus::Keep`, not `Focus::Clear` as Solium's move and resize
            // grabs use: those want the pointer to stop pointing at anything
            // for the duration, whereas a menu is being pointed *at* and must
            // keep receiving enter/motion so its entries highlight.
            pointer.set_grab(self, PopupPointerGrab::new(&grab), serial, Focus::Keep);
        }
        // Kept, so that locking can dismiss the chain: see `release_grabs`.
        self.popup_grab = Some(grab);
    }

    /// A window asking for the whole screen: `Solium::fullscreen`, which an
    /// X11 window's request and super+f take too (#361), on the monitor the
    /// client named if it named one.
    fn fullscreen_request(
        &mut self,
        surface: ToplevelSurface,
        wl_output: Option<smithay::reexports::wayland_server::protocol::wl_output::WlOutput>,
    ) {
        let Some(window) = self.window_for(surface.wl_surface()) else {
            return;
        };
        let output = wl_output.as_ref().and_then(Output::from_resource);
        self.client_fullscreen(&window, output);
    }

    /// A client asking to be minimized: `xdg_toplevel.set_minimized`, its
    /// own button for it. Done as `minimize` does it (#30). xdg has no
    /// request to come back; a minimized window is shown again by
    /// focusing it or by a script.
    /// `tests::real_client::reflow_on_close::minimize::a_client_asking_to_be_minimized_is_minimized`.
    fn minimize_request(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.window_for(surface.wl_surface()) {
            self.client_minimize(&window);
        }
    }

    /// A client asking to be maximised, by its own button, a double click on
    /// a titlebar it draws itself, or restoring the state it had last time:
    /// `Solium::client_maximize`, as an X11 window's request takes it (#445).
    /// smithay's default answered with a configure and no maximised state,
    /// so an Electron window emitted `maximize` and `unmaximize` together and
    /// stayed as it was. Under a layout a window in its tile stays there
    /// (#450).
    /// `real_client::client_maximize`.
    fn maximize_request(&mut self, surface: ToplevelSurface) {
        match self.window_for(surface.wl_surface()) {
            Some(window) => self.client_maximize(&window, true),
            None => {
                if surface.is_initial_configure_sent() {
                    surface.send_configure();
                }
            }
        }
    }

    /// And asking to be restored.
    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        match self.window_for(surface.wl_surface()) {
            Some(window) => self.client_maximize(&window, false),
            None => {
                if surface.is_initial_configure_sent() {
                    surface.send_configure();
                }
            }
        }
    }

    /// And asking for it back: `Solium::unfullscreen`.
    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.window_for(surface.wl_surface()) {
            self.client_unfullscreen(&window);
        }
    }

    /// A client asking to be dragged — what client-side decorations send when
    /// their own titlebar is grabbed.
    fn move_request(&mut self, surface: ToplevelSurface, seat: WlSeat, serial: Serial) {
        let asked = seat;
        let Some(seat) = Seat::<Self>::from_resource(&asked) else {
            return;
        };
        // Another person's is theirs to do (`crate::seats`).
        if self.seat != seat {
            self.on_seat(&seat, |state| state.move_request(surface, asked, serial));
            return;
        }
        let Some(start_data) = self.drag_start_data(&seat, surface.wl_surface(), serial) else {
            return;
        };
        let Some(window) = self.window_for(surface.wl_surface()) else {
            return;
        };
        let Some(location) = self.space.element_location(&window) else {
            return;
        };
        let Some(pointer) = seat.get_pointer() else {
            return;
        };

        if self.offer(&window, solium_wm_protocol::Request::Move) {
            return;
        }
        MoveGrab::start(self, &pointer, start_data, window, location, serial);
        // Its `begin`, told before the client's next motion can move it.
        crate::input::grab::settle_drags(self, true);
    }

    /// And asking to be resized by an edge, as one that draws its own borders
    /// does when they are pressed: by the same drag the compositor's own
    /// border starts. Not a fullscreen or maximised window, whose size is
    /// not the pointer's to say.
    /// `tests::real_client::follow::operation::a_client_resizes_itself_by_an_edge`.
    fn resize_request(
        &mut self,
        surface: ToplevelSurface,
        seat: WlSeat,
        serial: Serial,
        edges: smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::ResizeEdge,
    ) {
        let Some(name) = crate::input::touch::edge_name(edges) else {
            return;
        };
        let asked = seat;
        let Some(seat) = Seat::<Self>::from_resource(&asked) else {
            return;
        };
        // Another person's is theirs to do (`crate::seats`).
        if self.seat != seat {
            self.on_seat(&seat, |state| {
                state.resize_request(surface, asked, serial, edges)
            });
            return;
        }
        let Some(start_data) = self.drag_start_data(&seat, surface.wl_surface(), serial) else {
            return;
        };
        let Some(window) = self.window_for(surface.wl_surface()) else {
            return;
        };
        let Some(pointer) = seat.get_pointer() else {
            return;
        };
        let states = window_state::states(&window);
        if states.fullscreen || states.maximized {
            return;
        }
        if self.offer(
            &window,
            solium_wm_protocol::Request::Resize(name.to_owned()),
        ) {
            return;
        }
        let Some(outer) = self.outer_geometry(&window) else {
            return;
        };
        if crate::input::resize::busy(self) {
            return;
        }
        if self
            .pointer
            .assert(Some(crate::input::resize::cursor(edges)))
        {
            self.redraw = true;
        }
        crate::input::resize::start(self, &pointer, start_data, (window, outer), edges, serial);
        crate::input::grab::settle_drags(self, true);
    }

    /// A popup asking to be moved — a submenu re-anchoring as the pointer
    /// walks down its parent, or a reactive popup whose window has moved.
    ///
    /// Through `place_popup` for the same reason `new_popup` is: this used to
    /// take the positioner's raw geometry, so a submenu that opened inside the
    /// screen and then repositioned towards an edge was pushed off it by the
    /// very request meant to keep it visible.
    fn reposition_request(
        &mut self,
        surface: PopupSurface,
        positioner: PositionerState,
        token: u32,
    ) {
        self.place_popup(&surface, positioner);
        surface.send_repositioned(token);
    }
}

/// Whether a popup grab may take a device that something already holds.
///
/// The three arguments are what the seat can answer about one device: whether
/// it is grabbed at all, whether the grab's serial is the one this popup is
/// being grabbed with, and whether it is the serial of the parent popup's
/// grab. A free device is takeable; so is one already held by this chain,
/// which is the submenu case and the common one. Anything else belongs to
/// somebody — one of Solium's own move or resize grabs, or another client's
/// menu — and the request is declined.
///
/// Booleans rather than the handles themselves so the rule can be tested
/// without a seat, a client and a live popup, none of which exist in a unit
/// test. See `a_grab_held_by_a_stranger_is_refused`.
pub(super) const fn may_grab(grabbed: bool, this_popup: bool, its_parent: bool) -> bool {
    !grabbed || this_popup || its_parent
}

/// The rectangle a popup has to stay inside, in the coordinates its positioner
/// speaks.
///
/// A positioner's geometry is relative to the *parent surface's* window
/// geometry, and the screen is in the compositor's coordinates, so the two
/// have to be brought together before `get_unconstrained_geometry` can compare
/// them. Two translations separate them: where the root toplevel's window
/// geometry sits on the desktop, and — for a submenu — how far down the chain
/// of parent popups this one hangs.
///
/// Expressed as a subtraction from the screen rather than an addition to the
/// popup because the popup's position is the unknown: it is what the
/// positioner is about to work out.
pub(super) fn popup_target(
    screen: Rectangle<i32, Logical>,
    root: Point<i32, Logical>,
    parents: Point<i32, Logical>,
) -> Rectangle<i32, Logical> {
    Rectangle::new(screen.loc - root - parents, screen.size)
}

impl Solium {
    /// Work out where a popup goes and put it in the pending state.
    ///
    /// The positioner is stored alongside the geometry because a *reactive*
    /// popup is re-constrained later, when its window moves or the screen
    /// changes, and the rules to re-run it with are the ones the client sent
    /// with the original request.
    ///
    /// The unconstrained geometry when there is a screen to constrain
    /// against, and the client's own placement when there is not — a popup
    /// rooted in something that is not a mapped window, which today means a
    /// layer surface's menu. That fallback is the behaviour this whole path
    /// replaces, so the worst case is what every popup used to get.
    fn place_popup(&self, surface: &PopupSurface, positioner: PositionerState) {
        let geometry = match self.popup_screen(surface, positioner) {
            Some(target) => positioner.get_unconstrained_geometry(target),
            None => positioner.get_geometry(),
        };
        surface.with_pending_state(|state| {
            state.positioner = positioner;
            state.geometry = geometry;
        });
    }

    /// The screen a popup must fit on, in its positioner's coordinates.
    ///
    /// The monitor under the popup's *anchor point* rather than the one its
    /// window is mostly on. They differ exactly where it matters: a window
    /// straddling two screens has a right-click menu that belongs to whichever
    /// screen the pointer was over, and constraining it to the other one would
    /// shove it back across the seam it was opened on.
    fn popup_screen(
        &self,
        surface: &PopupSurface,
        positioner: PositionerState,
    ) -> Option<Rectangle<i32, Logical>> {
        let popup = PopupKind::Xdg(surface.clone());
        let root = find_popup_root_surface(&popup).ok()?;
        let window = self.window_for(&root)?;
        // `element_location` is the window *geometry* origin, which is the
        // origin a positioner measures from — not the buffer origin, which for
        // a client with its own shadows is a couple of dozen pixels up and
        // left of it. `real_geometry` is that pairing, and `render.rs` places
        // popups against the same point.
        let real = self.real_geometry(&window)?;
        let parents = get_popup_toplevel_coords(&popup);
        let anchor = real.loc + parents + positioner.get_anchor_point();
        let output = self.output_at(anchor)?;
        let screen = self.space.output_geometry(&output)?;
        Some(popup_target(screen, real.loc, parents))
    }

    /// Send a popup its first configure, so it can draw.
    ///
    /// The same omission `configure_layer` was written for, and with the same
    /// consequence: xdg-shell forbids a client to attach a buffer before it
    /// has been configured once, Smithay deliberately leaves the initial
    /// configure to the compositor, and nothing here was sending one. A menu
    /// was created, tracked, and then waited forever for an event that was
    /// never coming — which is why Firefox's context menus did not merely
    /// appear in the wrong place, they did not appear.
    ///
    /// It also matters to the placement above. `PopupKind::location`, which is
    /// what the renderer positions a popup by, reads the *current* geometry,
    /// and `current` is only taken from the client's ack — so until a
    /// configure goes out, every popup's position stays at the default of
    /// (0, 0) no matter what `place_popup` computed.
    ///
    /// On commit rather than at `new_popup` because that is what the protocol
    /// says: the configure answers the surface's first commit. Sending one
    /// earlier would carry a size the client had not finished asking for.
    fn configure_popup(&mut self, surface: &WlSurface) {
        // Only xdg popups. An input-method popup is positioned by the
        // text-input protocol and has no configure of this kind.
        let Some(PopupKind::Xdg(popup)) = self.popups.find_popup(surface) else {
            return;
        };
        if popup.is_initial_configure_sent() {
            return;
        }
        if let Err(err) = popup.send_configure() {
            // Not fatal, and not ours to retry: the two failures Smithay
            // reports here are a client too old to be re-configured and a
            // non-reactive positioner, both of which mean the popup keeps the
            // geometry it already has.
            tracing::warn!(?err, "could not configure a popup");
        }
    }

    /// Validate a client's request to start a drag.
    ///
    /// A client may only be dragged from a press it actually received: the
    /// serial has to match the live grab, and the surface that was pressed has
    /// to belong to the same client as the one asking. Without both checks any
    /// client could start a drag of any window at any time.
    fn drag_start_data(
        &self,
        seat: &Seat<Self>,
        surface: &WlSurface,
        serial: Serial,
    ) -> Option<GrabStartData<Self>> {
        use smithay::reexports::wayland_server::Resource;

        let pointer = seat.get_pointer()?;
        if !pointer.has_grab(serial) {
            return None;
        }
        let start_data = pointer.grab_start_data()?;
        let (focused, _) = start_data.focus.as_ref()?;
        if !focused.id().same_client_as(&surface.id()) {
            return None;
        }
        Some(start_data)
    }
}

impl WlrLayerShellHandler for Solium {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.layer_shell_state
    }

    fn new_layer_surface(
        &mut self,
        surface: WlrLayerSurface,
        wl_output: Option<smithay::reexports::wayland_server::protocol::wl_output::WlOutput>,
        _layer: Layer,
        namespace: String,
    ) {
        // A surface may name an output or leave the choice to us; a shell that
        // puts a bar on each screen names one per bar, and that is the request
        // that has to be honoured for the second screen to get a bar at all.
        //
        // The primary monitor when it names none, and not the active one: a
        // dock connects at startup, and where the pointer happened to be then
        // is not a decision anybody made. See `primary_output`.
        let output = wl_output
            .as_ref()
            .and_then(Output::from_resource)
            .or_else(|| self.primary_output());
        let Some(output) = output else {
            tracing::warn!(
                namespace,
                "a layer surface arrived with no output to put it on"
            );
            return;
        };

        // The protocol object becomes a desktop surface, which is what carries
        // the geometry and can be arranged.
        let surface = LayerSurface::new(surface, namespace.clone());
        if let Err(err) = layer_map_for_output(&output).map_layer(&surface) {
            tracing::warn!(?err, namespace, "could not map a layer surface");
            return;
        }
        // Arranging assigns the size and position the client is waiting to be
        // told; it must happen before the client can draw anything.
        layer::arrange(&output);
        tracing::info!(namespace, monitor = output.name(), "layer surface mapped");
    }

    fn ack_configure(&mut self, _surface: WlSurface, _configure: LayerSurfaceConfigure) {}

    fn layer_destroyed(&mut self, surface: WlrLayerSurface) {
        // Unmapped *and* rearranged: the exclusive zone it held is now free,
        // and the work area is wrong until someone recomputes it.
        for output in self.space.outputs().cloned().collect::<Vec<_>>() {
            let mut map = layer_map_for_output(&output);
            let found = map
                .layers()
                .find(|layer| layer.layer_surface() == &surface)
                .cloned();
            if let Some(layer) = found {
                map.unmap_layer(&layer);
                drop(map);
                layer::arrange(&output);
            }
        }
        tracing::info!("layer surface gone");
        self.settle_focus();
    }
}

/// KDE's server-decoration protocol, which is how GTK3 asks for a frame
/// (#61): what it asks is remembered as `xdg-decoration`'s is, and `frames`
/// decides what it gets (`Solium::decide_frame`), which it is told through
/// the object it made. A GTK3 client takes the compositor's frame when the
/// default offered is server-side and asks to draw its own when it means to,
/// as Firefox does for its tabs.
impl smithay::wayland::shell::kde::decoration::KdeDecorationHandler for Solium {
    fn kde_decoration_state(
        &self,
    ) -> &smithay::wayland::shell::kde::decoration::KdeDecorationState {
        &self.kde_decoration_state
    }

    fn new_decoration(
        &mut self,
        surface: &WlSurface,
        decoration: &smithay::reexports::wayland_protocols_misc::server_decoration::server::org_kde_kwin_server_decoration::OrgKdeKwinServerDecoration,
    ) {
        crate::framing::note_kde(surface, Some(decoration.clone()));
    }

    fn request_mode(
        &mut self,
        surface: &WlSurface,
        _decoration: &smithay::reexports::wayland_protocols_misc::server_decoration::server::org_kde_kwin_server_decoration::OrgKdeKwinServerDecoration,
        mode: smithay::reexports::wayland_server::WEnum<
            smithay::reexports::wayland_protocols_misc::server_decoration::server::org_kde_kwin_server_decoration::Mode,
        >,
    ) {
        let smithay::reexports::wayland_server::WEnum::Value(mode) = mode else {
            return;
        };
        crate::framing::note(surface, crate::framing::asked_through_kde(mode));
        if let Some(toplevel) = self
            .window_for(surface)
            .and_then(|window| window.toplevel().cloned())
        {
            self.decide_frame(&toplevel);
        } else {
            // Asked before its toplevel: told what it asked, and decided at
            // its first frame.
            crate::framing::tell_kde(surface, mode == smithay::reexports::wayland_protocols_misc::server_decoration::server::org_kde_kwin_server_decoration::Mode::Server);
        }
    }

    fn release(
        &mut self,
        _decoration: &smithay::reexports::wayland_protocols_misc::server_decoration::server::org_kde_kwin_server_decoration::OrgKdeKwinServerDecoration,
        surface: &WlSurface,
    ) {
        crate::framing::note_kde(surface, None);
    }
}

smithay::delegate_kde_decoration!(Solium);

/// What a client asks through `xdg-decoration` is remembered, and `frames`
/// decides what it gets: `Solium::decide_frame` (#462).
impl XdgDecorationHandler for Solium {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        crate::framing::note(toplevel.wl_surface(), crate::framing::Asked::Unset);
        self.decide_frame(&toplevel);
    }

    fn request_mode(&mut self, toplevel: ToplevelSurface, mode: Mode) {
        let asked = if mode == Mode::ClientSide {
            crate::framing::Asked::Client
        } else {
            crate::framing::Asked::Server
        };
        crate::framing::note(toplevel.wl_surface(), asked);
        self.decide_frame(&toplevel);
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        crate::framing::note(toplevel.wl_surface(), crate::framing::Asked::Unset);
        self.decide_frame(&toplevel);
    }
}

impl Solium {
    /// Whether Solium draws a Wayland window's frame: `frames` asked of what
    /// its client said (`framing::asked`) and its `app_id` (#462).
    pub(crate) fn frames_window(&self, toplevel: &ToplevelSurface) -> bool {
        let surface = toplevel.wl_surface();
        let app_id = with_states(surface, |states| {
            states
                .data_map
                .get::<XdgToplevelSurfaceData>()
                .and_then(|data| data.lock().ok())
                .and_then(|attributes| attributes.app_id.clone())
        })
        .unwrap_or_default();
        self.frames
            .policy_for(&app_id)
            .server_side(crate::framing::asked(surface))
    }

    /// Frame a Wayland window or leave it bare, as [`Self::frames_window`]
    /// says, and tell its client: the one place that decision is acted on
    /// (#462), for the client asking, its `app_id` changing, and the policy
    /// changing. A window that never asked and has not been shown yet is
    /// left to its first frame, which is where `introduce` decides it: told
    /// nothing before then, it is still `Frame::Pending`.
    pub(crate) fn decide_frame(&mut self, toplevel: &ToplevelSurface) {
        let framed = self.frames_window(toplevel);
        let undecided = crate::framing::asked(toplevel.wl_surface())
            == crate::framing::Asked::Nothing
            && self
                .window_for(toplevel.wl_surface())
                .and_then(|window| self.panes.id_of(&window))
                .and_then(|id| self.panes.get(id))
                .is_none_or(|pane| matches!(pane.frame(), crate::pane::Frame::Pending));
        if undecided {
            return;
        }
        let mode = if framed {
            Mode::ServerSide
        } else {
            Mode::ClientSide
        };
        // Told again only when it changes: a frame rebuilt for the same answer
        // is a scene built for nothing.
        let now = toplevel.with_pending_state(|state| state.decoration_mode);
        let shown = self
            .window_for(toplevel.wl_surface())
            .and_then(|window| self.panes.id_of(&window))
            .and_then(|id| self.panes.get(id))
            .is_some_and(|pane| !matches!(pane.frame(), crate::pane::Frame::Pending));
        // A GTK3 client hears it through KDE's protocol (#61).
        crate::framing::tell_kde(toplevel.wl_surface(), framed);
        if now == Some(mode) && shown {
            return;
        }
        // A fullscreen window has no frame whatever it agreed, and leaving
        // fullscreen builds one from the agreed mode (`window_state`'s
        // `draws_its_own_frame`): so only the mode changes now, and the frame
        // follows it when the window comes back.
        let fullscreen = toplevel
            .with_pending_state(|state| state.states.contains(xdg_toplevel::State::Fullscreen));
        if fullscreen && shown {
            toplevel.with_pending_state(|state| state.decoration_mode = Some(mode));
            if toplevel.is_initial_configure_sent() {
                toplevel.send_pending_configure();
            }
            return;
        }
        self.decorate(toplevel, mode);
    }

    /// [`Self::decide_frame`] for every Wayland window: `frames` changed.
    pub(crate) fn decide_frames(&mut self) {
        let toplevels: Vec<ToplevelSurface> = self
            .panes
            .iter()
            .filter(|pane| pane.managed())
            .filter_map(|pane| pane.client().and_then(Window::toplevel).cloned())
            .collect();
        for toplevel in toplevels {
            self.decide_frame(&toplevel);
        }
    }

    /// Agree a decoration mode with a client and act on it.
    pub(super) fn decorate(&mut self, toplevel: &ToplevelSurface, mode: Mode) {
        let server_side = mode != Mode::ClientSide;

        toplevel.with_pending_state(|state| {
            state.decoration_mode = Some(if server_side {
                Mode::ServerSide
            } else {
                Mode::ClientSide
            });
        });

        // The frame belongs to the pane, so a client with no pane gets none.
        // It has still been told its mode, which is the part it is waiting on.
        let window = self.window_for(toplevel.wl_surface());
        // Nor does an unmanaged one: a window standing in for a launch is
        // bare until it becomes an ordinary window, and is framed then from
        // the mode agreed here (#295, `Solium::promote`).
        let Some(id) = window
            .as_ref()
            .and_then(|window| self.panes.id_of(window))
            .filter(|id| self.panes.get(*id).is_some_and(Pane::managed))
        else {
            tracing::debug!(server_side, "decoration agreed for a window with no pane");
            if toplevel.is_initial_configure_sent() {
                toplevel.send_pending_configure();
            }
            return;
        };

        // **A window still arriving in a launch's window keeps that window's
        // shape** (#295): the launch's window reserved room for a frame, and
        // a client drawing its own takes that room away. Its client rectangle
        // is grown into it again below, so the window is the shape it was
        // while it waited, rather than a titlebar shorter.
        let arriving = self
            .panes
            .get(id)
            .filter(|held| held.arriving())
            .map(|held| self.pane_outer(held));

        // Framed either way (#102, #462): a client drawing its own titlebar
        // is framed client-side, with the style's `clientSideInsets`, and the
        // style draws around it what it can. Only `pane = "none"` leaves it
        // bare, as it does every window.
        let real = window
            .as_ref()
            .and_then(|window| self.real_geometry(window));
        let width = real.map_or(TITLEBAR_HEIGHT * 20, |real| real.size.w);
        let height = real.map_or(TITLEBAR_HEIGHT * 15, |real| real.size.h);
        self.decorations
            .insert_drawn(&mut self.panes, id, width, height, !server_side);
        // A maximised window fills the work area with the frame it has now.
        if let Some(window) = window.as_ref() {
            self.refit_maximised(window);
        }
        if let Some(outer) = arriving
            && let Some(window) = window.as_ref()
        {
            let slot = inner(outer, self.insets_of(id));
            if let Some(held) = self.panes.get_mut(id) {
                held.set_slot(slot);
            }
            size_window(window, slot);
            self.hold_arrival(id, window, self.clock.now());
        }

        // The client has to learn its mode before it draws, or it decides for
        // itself and draws a frame we then draw over.
        if toplevel.is_initial_configure_sent() {
            toplevel.send_pending_configure();
        }
        tracing::debug!(server_side, "decoration mode agreed");
    }
}

impl XdgActivationHandler for Solium {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.activation_state
    }

    /// A window asking to be brought forward.
    fn request_activation(
        &mut self,
        token: XdgActivationToken,
        data: XdgActivationTokenData,
        surface: WlSurface,
    ) {
        // Ours, from a launch: the window belongs in the one we opened for it
        // -- unless it was there before the launch, which `claim_into` says
        // as `Relaunched` once it has dissolved the launch's window (#177).
        let claimed = match data.user_data.get::<LaunchedFor>() {
            Some(launched) => self.claim_into(launched.0, &surface),
            None => Claimed::Ordinary,
        };
        if claimed == Claimed::Arrived {
            self.activation_state.remove_token(&token);
            return;
        }

        // Anyone else's: a window asking for focus, which is what the protocol
        // is for. **Any client can make a token**, so one counts only with the
        // user's hand behind it, which `activation.rs` tells: Solium's own,
        // made for a notification's action or a tray item, or a client's with
        // the serial of a press it was just given (#136). Any other leaves the
        // keyboard where it is and the window urgent, and the scripts are told
        // `refused`, so that none follows it:
        // `asking::a_token_a_client_mints_itself_does_not_take_the_keyboard`.
        // So does a window that waits for the hand itself (`focus-by-hand`).
        //
        // **A window on a workspace nobody is looking at is refused before it
        // is focused**, and it is refused rather than focused and handed back.
        // Focused first, as it was until #134's third review, it was raised,
        // told it had the keyboard and the clipboard, and announced to the
        // scripts as focused -- and then `hand_off_keyboard`'s `settle_focus`
        // gave the keyboard to the window under the pointer or the topmost,
        // which with two tiles on screen need not be the one that had it
        // (`a_genuine_activation_of_a_window_on_a_hidden_workspace_leaves_the_keyboard_exactly_where_it_was`).
        // `carried_by_a_selection` asks it of the desk the window is on, not of
        // where its frame lands, so a column scrolled off a hidden desk and a
        // window being closed there are refused as well
        // (`a_genuine_activation_of_a_column_scrolled_off_a_hidden_workspace_leaves_the_keyboard_exactly_where_it_was`,
        // `a_genuine_activation_of_a_window_being_closed_on_a_hidden_workspace_leaves_the_keyboard_exactly_where_it_was`),
        // and so is a desk faded to nothing
        // (`a_genuine_activation_of_a_window_a_selection_fades_to_nothing_leaves_the_keyboard_exactly_where_it_was`);
        // while a column scrolled off the desk in view is still focused, which
        // is how the strip brings it back
        // (`a_genuine_activation_of_a_column_scrolled_off_screen_brings_it_back_with_the_keyboard`).
        //
        // **So is a window being closed, wherever it is**: `Pane::leaving`, on
        // its way off the screen. Until #134's fifth review one on the desk in
        // view was focused, found to be headed nowhere, and handed off -- and
        // the keyboard went to the tile under the pointer
        // (`a_genuine_activation_of_a_window_being_closed_on_the_desk_in_view_leaves_the_keyboard_exactly_where_it_was`,
        // and on one tile `a_genuine_activation_of_a_window_being_closed_does_not_keep_the_keyboard`).
        //
        // A window still headed nowhere the user can see once it is focused
        // and the layouts have had their say -- one a script holds invisible
        // on the desk in view, say -- gives the keyboard up again, to whatever
        // `settle_focus` picks
        // (`a_genuine_activation_of_a_window_its_own_frame_hides_does_not_keep_the_keyboard`).
        // Before #134's second review it kept it, and every key typed went
        // somewhere nobody could see.
        //
        // **Switching to that workspace is the scripts' decision**, not the
        // compositor's, which does not know what a workspace is. So once it
        // has answered, they are told: `activate(id, why)`, below. For a
        // launch's token on a window that was already running the shipped
        // `workspaces.lua` shows the window's workspace and focuses it, as a
        // dock does for a running application
        // (`relaunch::relaunching_an_application_whose_window_is_on_another_workspace_keeps_it_there_and_brings_it_into_view`).
        // For any other token it does nothing more: a click on a notification
        // for a window on a hidden desk still changes nothing on screen, and
        // the typing does not go with it
        // (`relaunch::a_genuine_activation_is_told_as_a_request_and_the_view_stays_where_it_is`).
        if let Some(window) = self.window_for(&surface) {
            let pane = self.panes.id_of(&window);
            let refused = claimed == Claimed::Ordinary
                && (!self.asked_by_hand(&data)
                    || pane.is_some_and(|pane| self.by_hand.contains(&pane.get())));
            if pane
                .and_then(|pane| self.panes.get(pane))
                .is_some_and(Pane::leaving)
            {
                tracing::debug!(
                    "a window being closed asked to be brought forward, and the keyboard stayed \
                     where it was"
                );
            } else if refused {
                // A window that has the keyboard already wants nothing more.
                if let Some(pane) = pane.filter(|_| !self.is_focused(&window)) {
                    self.urgent.insert(pane.get());
                    self.redraw = true;
                }
                tracing::debug!(
                    "a window asked to be brought forward with no press of the user's behind \
                     it, and the keyboard stayed where it was"
                );
            } else if pane.is_some_and(|pane| self.carried_by_a_selection(pane)) {
                // That refusal is this window wanting you: it is urgent until
                // it is focused (03 §3.2.17). Nothing else about this refusal
                // damages anything, so without asking for a frame here the
                // models (published only in `render::prepare`) would not
                // show it until some unrelated redraw came along.
                // `state::tests::real_client::reflow_on_close::keyboard_at_open::a_refused_activation_marks_the_window_urgent_until_it_is_focused`.
                if let Some(pane) = pane {
                    self.urgent.insert(pane.get());
                    self.redraw = true;
                }
                tracing::debug!(
                    "a window on a workspace nobody is looking at asked to be brought forward, \
                     and the keyboard stayed where it was"
                );
            } else {
                tracing::debug!("a window asked to be brought forward");
                self.focus_window(
                    &window,
                    SERIAL_COUNTER.next_serial(),
                    crate::script::FocusSource::Activate,
                );
                if !pane.is_some_and(|pane| self.pane_on_stage(pane)) {
                    tracing::debug!(
                        "a window asked to be brought forward where nobody can see it, and the \
                         keyboard went back on screen"
                    );
                    self.hand_off_keyboard(&window);
                    // Turned down as well, since nobody can see it, so it is
                    // urgent as a window on a hidden desk is.
                    // `state::tests::real_client::reflow_on_close::keyboard_at_open::a_genuine_activation_of_a_window_its_own_frame_hides_does_not_keep_the_keyboard`.
                    if let Some(pane) = pane {
                        self.urgent.insert(pane.get());
                    }
                }
            }
            if let Some(pane) = pane {
                self.trigger_activate(pane, if refused { "refused" } else { claimed.why() });
            }
        }
        self.activation_state.remove_token(&token);
    }
}
smithay::delegate_xdg_activation!(Solium);

impl FractionalScaleHandler for Solium {
    /// A client has asked what scale it is really drawn at.
    ///
    /// `fractional_scale_for` has the answer, and how it is worked out; this
    /// is only the protocol's first-ask moment. The other one -- an output's
    /// scale changing later, after a client already asked -- is
    /// `resend_fractional_scale`, called from `scale_outputs`.
    fn new_fractional_scale(
        &mut self,
        surface: smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
    ) {
        let scale = self.fractional_scale_for(&surface);
        with_states(&surface, |states| {
            with_fractional_scale(states, |fractional| {
                fractional.set_preferred_scale(scale);
            });
        });
    }
}
smithay::delegate_fractional_scale!(Solium);
// No `delegate_screencopy!`: Smithay has no handler for it, so `screencopy.rs`
// writes the `Dispatch` impls itself and there is nothing to delegate to.

smithay::delegate_viewporter!(Solium);
smithay::delegate_presentation!(Solium);

impl PointerConstraintsHandler for Solium {
    /// A client has asked for the pointer to be held still or kept inside a
    /// region.
    ///
    /// Granted straight away when the surface already has the pointer. A
    /// constraint is a request from a window that believes it is being used —
    /// a game entering mouse-look — and the honest test of that is whether the
    /// pointer is over it. One that is not is left inactive; the protocol
    /// expects it to be activated later, and the pointer arriving is when.
    fn new_constraint(
        &mut self,
        _surface: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
        _pointer: &smithay::input::pointer::PointerHandle<Self>,
    ) {
        // Deliberately not activated here.
        //
        // This runs inside the client's own `lock_pointer` request, and
        // activating sends `locked()` straight back down the same dispatch --
        // before the client has finished setting up. Firefox creates its
        // relative pointer six microseconds after asking for the lock and
        // attaches its handlers after that; `locked()` arriving in between was
        // discarded, and a lock the client never saw confirmed is a lock it
        // does not act on. The relative motion was delivered perfectly and the
        // page ignored every event of it.
        //
        // So it is activated on the next pointer motion instead, in `held`,
        // which is both a later dispatch and the first moment the answer
        // actually matters.
        tracing::debug!("a window asked for the pointer");
    }

    /// A locked pointer's client saying where it would like the cursor left.
    ///
    /// Taken as advice and acted on when the lock ends, which is what the hint
    /// is for: a game that locked the pointer in the middle of its window wants
    /// it back in the middle, not wherever it happened to be when the lock was
    /// taken.
    fn cursor_position_hint(
        &mut self,
        surface: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
        pointer: &smithay::input::pointer::PointerHandle<Self>,
        location: Point<f64, Logical>,
    ) {
        let active = with_pointer_constraint(surface, pointer, |constraint| {
            constraint.is_some_and(|constraint| constraint.is_active())
        });
        if !active {
            return;
        }
        if let Some(origin) = self
            .window_for(surface)
            .and_then(|window| self.real_geometry(&window))
        {
            self.constraint_hint = Some(origin.loc.to_f64() + location);
        }
    }
}
smithay::delegate_pointer_constraints!(Solium);
smithay::delegate_relative_pointer!(Solium);

impl SeatHandler for Solium {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seat_state
    }

    /// Both client-side cursor sources arrive here, and which one it was is
    /// readable off the variant.
    ///
    /// `Surface` and `Hidden` are `wl_pointer.set_cursor`: the client
    /// rasterised a cursor itself and we draw its pixels. `Named` is
    /// `wp_cursor_shape_v1.set_shape` — the only thing that can produce one,
    /// since `set_cursor` carries a surface or nothing — and it means the
    /// client named a shape and left the picture to us. Dropping either on the
    /// floor leaves every application with our arrow, which for the named case
    /// is exactly what #24 was: a text field that never showed an I-beam.
    ///
    /// Through `show` rather than assigned, so that a client alternating
    /// between its own two mechanisms cannot leave a fragment of the other
    /// behind. See `cursor::Pointer::show`, which is the only writer and where
    /// the precedence between all three sources is set out.
    ///
    /// **And it damages the screen, which is not optional.** Both backends draw
    /// only when something has changed — `tty.rs`'s loop and `winit.rs`'s make
    /// the same test, each with a comment arguing for it — and a client's reply
    /// to `wl_pointer.enter` arrives a round trip *after* the motion that
    /// provoked it, by which time the frame that motion caused has already been
    /// drawn. Without this, moving onto a text field and stopping leaves the
    /// old arrow sitting there until something unrelated damages the screen,
    /// and jiggling the mouse is the only way to see the I-beam.
    ///
    /// It cost nothing before #24 only because `Named(_)` was discarded, so the
    /// picture genuinely did not change. It is now the main visible path of the
    /// whole feature, and a feature that only works while the mouse is moving
    /// reads as a broken one.
    ///
    /// On the seat it names: another person's pointer has a picture of its
    /// own (`crate::seats`).
    fn cursor_image(&mut self, seat: &Seat<Self>, image: CursorImageStatus) {
        self.on_seat(seat, |state| state.pointer.show(image));
        self.redraw = true;
    }
    /// Text-input focus follows the keyboard's:
    /// `text_input::tests::a_field_whose_window_loses_the_keyboard_is_gone`.
    /// So do the shortcuts a window asked for (#58): see `shortcuts_inhibit`.
    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        self.on_seat(seat, |state| {
            state.remember_layer_focus(focused);
            if state.first_seat_acts() {
                state.text_input_focus(focused);
                state.settle_inhibitors(focused);
            }
        });
    }
}

/// Required by smithay's `wp_cursor_shape_v1` dispatch, and empty on purpose.
///
/// The protocol hands out a shape device for a `wl_pointer` *or* for a
/// `zwp_tablet_tool_v2`, so its `Dispatch` impl is bound on `TabletSeatHandler`
/// whether or not the compositor has tablets — see
/// `wayland/cursor_shape.rs:240`. Solium advertises no tablet manager, so no
/// client can ever hold a `zwp_tablet_tool_v2` to ask for one, and
/// `tablet_tool_image` is unreachable rather than unimplemented. The default
/// body discards the image, which is the right thing for a cursor that has no
/// device to be drawn for.
impl smithay::wayland::tablet_manager::TabletSeatHandler for Solium {}

impl DmabufHandler for Solium {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf_state
    }

    /// A client has built a buffer out of GPU memory and wants to know whether
    /// it is usable.
    ///
    /// Accepted on the strength of the format list the global was created with
    /// — the renderer's own — rather than by importing here, because the
    /// renderer belongs to the backend and this does not. The real import
    /// happens when the buffer is committed, and says so in the log if it
    /// fails. The honest cost: a client whose buffer we cannot import is told
    /// "yes" and then shows nothing, instead of being told "no" and falling
    /// back to shared memory.
    fn dmabuf_imported(
        &mut self,
        _global: &DmabufGlobal,
        _dmabuf: Dmabuf,
        notifier: ImportNotifier,
    ) {
        if let Err(err) = notifier.successful::<Self>() {
            tracing::warn!(?err, "could not accept a client's dmabuf");
        }
    }
}
delegate_dmabuf!(Solium);

impl SelectionHandler for Solium {
    type SelectionUserData = crate::exchange::Held;

    /// A Wayland client has copied something. Tell the X11 side it exists.
    ///
    /// Only that it exists, and in which formats — the data itself is not moved
    /// anywhere. X11 selections are the same idea: the owner advertises types
    /// and hands over bytes when someone asks. Copying a megabyte in one
    /// toolkit and pasting nothing in the other should cost nothing.
    fn new_selection(
        &mut self,
        ty: SelectionTarget,
        source: Option<SelectionSource>,
        _seat: Seat<Self>,
    ) {
        let mimes = source.map(|source| source.mime_types());
        if matches!(ty, SelectionTarget::Clipboard) {
            self.clipboard_changed(mimes.clone(), false);
        }
        self.offer_to_x11(ty, mimes);
    }

    /// Something asks for a selection the compositor offers: an X11 client's,
    /// recorded here and carried out by the backend (see
    /// `pending_selection`), or what a scene copied.
    fn send_selection(
        &mut self,
        ty: SelectionTarget,
        mime_type: String,
        fd: std::os::fd::OwnedFd,
        _seat: Seat<Self>,
        held: &crate::exchange::Held,
    ) {
        match held {
            crate::exchange::Held::X11 => self.pending_selection.push_back((ty, mime_type, fd)),
            crate::exchange::Held::Scene(text) => {
                self.exchange
                    .write(fd, std::sync::Arc::from(text.as_bytes()));
            }
        }
    }
}

impl Solium {
    /// Tell the X11 side who has a selection now, and in which formats.
    pub(crate) fn offer_to_x11(&mut self, ty: SelectionTarget, mimes: Option<Vec<String>>) {
        let Some(xwm) = self.xwm.as_mut().map(|xwm| &mut xwm.wm) else {
            return;
        };
        if let Err(err) = xwm.new_selection(ty, mimes) {
            tracing::warn!(?err, ?ty, "could not offer a selection to X11");
            return;
        }

        // Make the X server actually hear about it.
        //
        // `new_selection` issues `SetSelectionOwner` and does not flush, and
        // x11rb buffers requests -- so the ownership change sits in the output
        // buffer until something unrelated forces a flush, which is the next X
        // event to arrive. If none does, the X server still believes nobody
        // owns the selection: a client asking gets nothing, and the compositor
        // is never even consulted. Copying in a Wayland app and pasting in an
        // X11 one worked or did not depending on whether anything else
        // happened to be talking to X, which is as good as a coin toss.
        //
        // There is no public `flush` on `X11Wm`. This is a read-only query
        // that round-trips, and a round-trip has to flush the output buffer
        // before it can wait for the reply. The answer is discarded; the flush
        // is the point.
        let _ = xwm.get_randr_primary_output();
    }
}

impl OutputHandler for Solium {}

impl DataDeviceHandler for Solium {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }

    /// What smithay would choose, kept as it is chosen: what a drag would do
    /// is one of the things its scenes and its effects read
    /// (`crate::drag::offer`).
    fn action_choice(&mut self, available: DndAction, preferred: DndAction) -> DndAction {
        let chosen = default_action_chooser(available, preferred);
        self.drag.chose(chosen);
        chosen
    }
}
impl PrimarySelectionHandler for Solium {
    fn primary_selection_state(&self) -> &PrimarySelectionState {
        &self.primary_selection_state
    }
}
impl smithay::wayland::selection::wlr_data_control::DataControlHandler for Solium {
    fn data_control_state(
        &self,
    ) -> &smithay::wayland::selection::wlr_data_control::DataControlState {
        &self.data_control_state
    }
}
impl smithay::wayland::selection::ext_data_control::DataControlHandler for Solium {
    fn data_control_state(
        &self,
    ) -> &smithay::wayland::selection::ext_data_control::DataControlState {
        &self.ext_data_control_state
    }
}

impl ClientDndGrabHandler for Solium {
    /// A client has started a drag, and this is the only moment its icon is
    /// offered. See `Solium::drag` for why nothing can ask for it later.
    ///
    /// `icon` is `None` for a drag the client chose not to illustrate, which is
    /// ordinary and not a failure — a text selection dragged inside one window
    /// often has no icon at all. Stored as-is: the surface already carries the
    /// `dnd_icon` role, which smithay gave it in `data_device::device.rs`
    /// before this is called and which is what stops the same surface being a
    /// cursor or a toplevel at the same time.
    ///
    /// No cursor assertion is made here, and that is deliberate. A drag begun
    /// with the pointer installs a `DnDGrab` on it, so `pointer.is_grabbed()`
    /// is true for the whole gesture, and that one test holds *both* halves of
    /// the pointer: [`Solium::assert_cursor`] declines to recompute `chrome`,
    /// and `input::release_cursor` declines to clear `status` over the
    /// gaps the drag crosses. The drag owns the pointer until it ends, exactly
    /// as a resize drag does, and it needs no flag of its own to say so.
    ///
    /// So the compositor says nothing about the shape for the length of the
    /// drag — which is not the same as the shape being frozen, and the
    /// difference matters. The drag's own client may still change it, and is
    /// meant to: `wl_pointer.set_cursor` is accepted from the holder of a grab
    /// (`wayland/seat/pointer.rs:521`, and its comment names drag and drop),
    /// so a toolkit swapping between `dnd-copy` and `dnd-no-drop` as it crosses
    /// drop targets reaches [`SeatHandler::cursor_image`] mid-drag and is
    /// obeyed. What is held is the compositor's hands off it.
    ///
    /// **The grab is the pointer's only for a pointer-initiated drag.**
    /// `start_drag` installs it on whichever device the start serial came from:
    /// a pointer serial takes `PointerHandle::set_grab`, a touch serial takes
    /// `TouchHandle::set_grab` and returns before the pointer branch is ever
    /// reached — `selection/data_device/device.rs:95`. A drag begun with a
    /// finger therefore leaves `pointer.is_grabbed()` false for its whole
    /// length, and neither guard above holds anything. That is reachable rather
    /// than hypothetical: [`Solium::new`] calls `seat.add_touch()`, and
    /// `input::handle` routes `TouchDown` into it.
    ///
    /// It costs nothing because a finger moves no pointer. Both guarded
    /// writes sit on the pointer motion paths, so a touch drag reaches neither
    /// unless a mouse is moved alongside the finger — and at that point the
    /// pointer honestly is not the thing dragging, so describing what is under
    /// it is the right answer rather than a missed one. The icon is the
    /// finger's for the whole drag (`crate::drag::Carrier`).
    fn started(
        &mut self,
        source: Option<WlDataSource>,
        icon: Option<WlSurface>,
        _seat: Seat<Self>,
    ) {
        self.application_drags(source.as_ref());
        self.drag_started(source.as_ref(), icon);
    }

    /// The buttons came up. Whether the drop was accepted or refused, the icon
    /// stops being drawn now, or once what the configuration's `drag.drop` or
    /// `drag.refused` plays is over.
    ///
    /// **This is the reliable end of a drag, and the only one.** `DnDGrab`
    /// implements `PointerGrab::unset` (and `TouchGrab::unset`) as a call to
    /// its own `drop`, and `drop` calls this — so a grab taken away by
    /// something else, a cancelled touch, and an ordinary button release all
    /// arrive here. Clearing anywhere else would leave the icon painted over
    /// the session after the gesture that owned it was over.
    fn dropped(&mut self, target: Option<WlSurface>, validated: bool, _seat: Seat<Self>) {
        // One let go over a scene that takes drops is dropped there: no
        // application took it, and it has not been refused.
        let taken = validated || self.drag_over_scene();
        self.drag_let_go();
        self.drag_ended(target.as_ref(), taken);
    }
}

/// A drag a scene began (`crate::exchange`).
impl ServerDndGrabHandler for Solium {
    fn action(
        &mut self,
        action: smithay::reexports::wayland_server::protocol::wl_data_device_manager::DndAction,
        _seat: Seat<Self>,
    ) {
        self.drag_chose(action);
    }

    fn dropped(&mut self, _seat: Seat<Self>) {
        self.drag_let_go();
    }

    fn cancelled(&mut self, _seat: Seat<Self>) {
        self.application_drag_ended(false);
    }

    fn send(&mut self, mime_type: String, fd: std::os::fd::OwnedFd, _seat: Seat<Self>) {
        self.serve_drag(&mime_type, fd);
    }

    fn finished(&mut self, _seat: Seat<Self>) {
        self.application_drag_ended(true);
    }
}

/// `xdg_dialog_v1` -- a client saying a toplevel is a modal dialog.
///
/// The protocol is one flag on an object hung off a toplevel, and smithay
/// already keeps it: `set_modal`/`unset_modal` write
/// `XdgToplevelSurfaceRoleAttributes::modal`, and this handler is told only
/// when the value *changes* (`wayland/shell/xdg/dialog.rs` returns early when
/// it does not). So there is no state to mirror here; there is only the fact
/// that the layout's input just changed, and something has to say so.
///
/// ## What a non-modal dialog gets, and why
///
/// The protocol makes modality a flag on a dialog object rather than the
/// meaning of the object, so a client may create an `xdg_dialog_v1` for a
/// toplevel and never call `set_modal`. **Such a window gets the ordinary
/// treatment here: it is laid out like any other, with a share of the screen.**
///
/// It is worth being plain that this is not a free choice: with smithay 0.7 it
/// is the only one that can be implemented. Nothing reaches this compositor
/// when a dialog object is created. `XdgDialogHandler` has exactly one method,
/// the `modal_changed` below, and creating the object changes no flag; the
/// object itself is stored in `XdgShellSurfaceUserData::dialog`, which is
/// `pub(crate)` to smithay and has no accessor (`shell/xdg/handlers/surface.rs`
/// -- read the source, not the docs). So "this toplevel is a dialog but not a
/// modal one" is a state Solium cannot observe at all. Taking the other branch
/// would mean dispatching `xdg_wm_dialog_v1` ourselves and keeping a second
/// copy of state smithay already holds, which is how two answers to one
/// question get out of step.
///
/// That said, it is also the answer this would pick with the field in hand, and
/// that matters more than which one is cheap. What the protocol actually
/// *defines* for a non-modal dialog is nothing: `set_modal` is described as the
/// hint that the window must be addressed before its parent can be used again,
/// and the dialog object without it carries no stated behaviour, only the
/// possibility of future hints. The whole argument for lifting a window out of
/// the arrangement is that it is blocking the window underneath it and will be
/// gone in a moment. A dialog that blocks nothing has neither half of that: a
/// non-modal find bar or a colour picker is a window somebody keeps open beside
/// their document, and floating it in the middle of the screen, over the
/// document, is a worse answer than tiling it. Compare the X11 side, where the
/// same question is decided the same way for the same reason:
/// `xwayland::floats_over_its_parent` floats `Dialog` and not `Utility`.
///
/// If a toolkit is ever found creating dialog objects for prompts and leaving
/// `set_modal` unsent, this is the paragraph to revisit -- and the revision
/// would start with smithay, not here.
impl XdgDialogHandler for Solium {
    /// Re-run the layout, because a window just left the arrangement or
    /// rejoined it.
    ///
    /// `trigger_relayout` and nothing else. The alternative -- placing the
    /// dialog from here -- would put a second opinion about where a window goes
    /// next to the layout scripts' one, and the two would disagree the first
    /// time somebody wrote their own `tiling.lua`. Where a modal dialog goes is
    /// a layout question; that it *is* one is the only thing the compositor
    /// knows and the only thing it says.
    ///
    /// This is also what makes `unset_modal` work at all. Without it, a dialog
    /// that stopped being modal would sit floating until some unrelated event
    /// happened to re-run the layout, which on a quiet desktop is never.
    fn modal_changed(&mut self, toplevel: ToplevelSurface, is_modal: bool) {
        let id = self
            .window_for(toplevel.wl_surface())
            .and_then(|window| self.panes.id_of(&window))
            .map(crate::pane::PaneId::get);
        tracing::debug!(?id, is_modal, "a toplevel changed its modal hint");
        self.trigger_relayout();
    }
}

/// `xdg-foreign-v2` -- a window named as a parent by a client that does not
/// own it (#67).
///
/// A file chooser opened through the portal, a screen-share prompt and an
/// authentication dialog are drawn by another process than the application
/// they are about, so `xdg_toplevel.set_parent` cannot name the window they
/// belong to. The application exports its toplevel and is handed a string; it
/// passes the string to the portal, which imports it and parents its own
/// window to it with `zxdg_imported_v2.set_parent_of`.
///
/// **No state of our own, and no second path.** smithay writes the imported
/// parent into the same `XdgToplevelSurfaceRoleAttributes::parent` that
/// `set_parent` writes, and calls `XdgShellHandler::parent_changed` -- on the
/// import, and again when the export or the import is withdrawn and the
/// relationship goes with it. So `Solium::parent_of`, the layouts' centring on
/// the parent, a modal's stacking over it and `refused_with_a_dialog` all see
/// a portal's dialog exactly as they see an application's own. A parent that
/// is not ours to point at comes back `Parentage::Unknown`, as it does for
/// `set_parent`.
///
/// Nothing to gate. A handle is a random string only the exporting client is
/// given, so a window can be named by another client only if its own client
/// chose to hand it out; and importing one lets a client parent *its own*
/// window, nothing more.
impl XdgForeignHandler for Solium {
    fn xdg_foreign_state(&mut self) -> &mut XdgForeignState {
        &mut self.xdg_foreign_state
    }
}

/// `delegate_compositor!`, written out, for every object but `wl_subsurface`:
/// Solium is asked about one going before smithay's destructor for it runs.
/// See [`Solium::goes_with`].
mod compositor_dispatch {
    use super::Solium;
    use smithay::reexports::wayland_server::{
        Client, DataInit, Dispatch, DisplayHandle,
        backend::ClientId,
        delegate_dispatch, delegate_global_dispatch,
        protocol::{
            wl_callback::WlCallback,
            wl_compositor::WlCompositor,
            wl_region::WlRegion,
            wl_subcompositor::WlSubcompositor,
            wl_subsurface::{self, WlSubsurface},
            wl_surface::WlSurface,
        },
    };
    use smithay::wayland::compositor::{
        CompositorState, RegionUserData, SubsurfaceUserData, SurfaceUserData,
    };

    delegate_global_dispatch!(Solium: [WlCompositor: ()] => CompositorState);
    delegate_global_dispatch!(Solium: [WlSubcompositor: ()] => CompositorState);
    delegate_dispatch!(Solium: [WlCompositor: ()] => CompositorState);
    delegate_dispatch!(Solium: [WlSurface: SurfaceUserData] => CompositorState);
    delegate_dispatch!(Solium: [WlRegion: RegionUserData] => CompositorState);
    delegate_dispatch!(Solium: [WlCallback: ()] => CompositorState);
    delegate_dispatch!(Solium: [WlSubcompositor: ()] => CompositorState);

    impl Dispatch<WlSubsurface, SubsurfaceUserData> for Solium {
        fn request(
            state: &mut Self,
            client: &Client,
            resource: &WlSubsurface,
            request: wl_subsurface::Request,
            data: &SubsurfaceUserData,
            dhandle: &DisplayHandle,
            data_init: &mut DataInit<'_, Self>,
        ) {
            <CompositorState as Dispatch<WlSubsurface, SubsurfaceUserData, Self>>::request(
                state, client, resource, request, data, dhandle, data_init,
            );
        }

        fn destroyed(
            state: &mut Self,
            client: ClientId,
            resource: &WlSubsurface,
            data: &SubsurfaceUserData,
        ) {
            state.goes_with(data.surface());
            <CompositorState as Dispatch<WlSubsurface, SubsurfaceUserData, Self>>::destroyed(
                state, client, resource, data,
            );
        }
    }
}
delegate_shm!(Solium);
delegate_xdg_shell!(Solium);
delegate_xdg_decoration!(Solium);
smithay::delegate_xdg_dialog!(Solium);
smithay::delegate_xdg_foreign!(Solium);
// `wp_content_type_v1` (#71). No handler trait to implement: smithay stores
// what the client said on the surface, and `content_type_of` reads it.
smithay::delegate_content_type!(Solium);
delegate_layer_shell!(Solium);
delegate_seat!(Solium);
// Routes `wp_cursor_shape_manager_v1` and the per-pointer device it hands out.
// smithay's dispatch turns a `set_shape` into `SeatHandler::cursor_image` with
// a `CursorImageStatus::Named`, so the handler for this protocol is the seat
// handler above rather than a trait of its own.
smithay::delegate_cursor_shape!(Solium);
delegate_output!(Solium);
delegate_data_device!(Solium);
smithay::delegate_primary_selection!(Solium);
// A selection a clipboard manager sets reaches `new_selection` above like any
// other, so X11 clients are offered it without anything here (#52).
smithay::delegate_data_control!(Solium);
smithay::delegate_ext_data_control!(Solium);
smithay::delegate_xwayland_shell!(Solium);

impl smithay::wayland::drm_syncobj::DrmSyncobjHandler for Solium {
    fn drm_syncobj_state(&mut self) -> Option<&mut smithay::wayland::drm_syncobj::DrmSyncobjState> {
        self.explicit_sync.protocol.as_mut()
    }
}
