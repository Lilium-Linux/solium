//! `zwp_input_method_v2` against two real clients: an application with a text
//! field ([`Desk`]) and an input method of the test's own.

use std::os::fd::AsFd;

use smithay::backend::input::KeyState;
use smithay::input::keyboard::XkbConfig;
use smithay::output::{Mode, Output, PhysicalProperties, Scale, Subpixel};
use smithay::utils::{Rectangle, Transform};
use wayland_client::protocol::{
    wl_buffer, wl_callback, wl_compositor, wl_keyboard, wl_registry, wl_seat, wl_shm, wl_shm_pool,
    wl_surface,
};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, WEnum};
use wayland_protocols::ext::session_lock::v1::client::{
    ext_session_lock_manager_v1, ext_session_lock_v1,
};
use wayland_protocols::wp::text_input::zv3::client::zwp_text_input_v3::{
    self, ContentHint, ContentPurpose,
};
use wayland_protocols_misc::zwp_input_method_v2::client::{
    zwp_input_method_keyboard_grab_v2 as grab, zwp_input_method_manager_v2 as manager,
    zwp_input_method_v2 as method, zwp_input_popup_surface_v2 as popup,
};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
    zwp_virtual_keyboard_manager_v1, zwp_virtual_keyboard_v1,
};

use crate::seats::Asked;
use crate::text_input::tests::{Desk, enable};

const KEY_Q: u32 = 16;
const KEY_A: u32 = 30;
const KEY_SHIFT: u32 = 42;
const KEY_F5: u32 = 63;

#[derive(Default)]
struct Ime {
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    seat: Option<wl_seat::WlSeat>,
    manager: Option<manager::ZwpInputMethodManagerV2>,
    keyboards: Option<zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1>,
    locks: Option<ext_session_lock_manager_v1::ExtSessionLockManagerV1>,
    heard: Vec<String>,
    /// What the grab was sent: evdev codes and whether each went down.
    keys: Vec<(u32, bool)>,
    keymaps: usize,
    rectangle: Option<(i32, i32, i32, i32)>,
}

impl Dispatch<wl_registry::WlRegistry, ()> for Ime {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        (): &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let wl_registry::Event::Global {
            name, interface, ..
        } = event
        else {
            return;
        };
        match interface.as_str() {
            "wl_compositor" => state.compositor = Some(registry.bind(name, 4, qh, ())),
            "wl_shm" => state.shm = Some(registry.bind(name, 1, qh, ())),
            "wl_seat" => state.seat = Some(registry.bind(name, 1, qh, ())),
            "zwp_input_method_manager_v2" => state.manager = Some(registry.bind(name, 1, qh, ())),
            "zwp_virtual_keyboard_manager_v1" => {
                state.keyboards = Some(registry.bind(name, 1, qh, ()));
            }
            "ext_session_lock_manager_v1" => state.locks = Some(registry.bind(name, 1, qh, ())),
            _ => {}
        }
    }
}

impl Dispatch<method::ZwpInputMethodV2, ()> for Ime {
    fn event(
        state: &mut Self,
        _: &method::ZwpInputMethodV2,
        event: method::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let said = match event {
            method::Event::Activate => "activate".to_owned(),
            method::Event::Deactivate => "deactivate".to_owned(),
            method::Event::SurroundingText {
                text,
                cursor,
                anchor,
            } => format!("surrounding:{text}:{cursor}:{anchor}"),
            method::Event::ContentType {
                purpose: WEnum::Value(purpose),
                ..
            } => format!("purpose:{purpose:?}"),
            method::Event::Done => "done".to_owned(),
            method::Event::Unavailable => "unavailable".to_owned(),
            _ => return,
        };
        state.heard.push(said);
    }
}

impl Dispatch<grab::ZwpInputMethodKeyboardGrabV2, ()> for Ime {
    fn event(
        state: &mut Self,
        _: &grab::ZwpInputMethodKeyboardGrabV2,
        event: grab::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            grab::Event::Keymap { .. } => state.keymaps += 1,
            grab::Event::Key {
                key,
                state: WEnum::Value(way),
                ..
            } => state
                .keys
                .push((key, way == wl_keyboard::KeyState::Pressed)),
            _ => {}
        }
    }
}

impl Dispatch<popup::ZwpInputPopupSurfaceV2, ()> for Ime {
    fn event(
        state: &mut Self,
        _: &popup::ZwpInputPopupSurfaceV2,
        event: popup::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let popup::Event::TextInputRectangle {
            x,
            y,
            width,
            height,
        } = event
        {
            state.rectangle = Some((x, y, width, height));
        }
    }
}

wayland_client::delegate_noop!(Ime: ignore wl_compositor::WlCompositor);
wayland_client::delegate_noop!(Ime: ignore wl_surface::WlSurface);
wayland_client::delegate_noop!(Ime: ignore wl_shm::WlShm);
wayland_client::delegate_noop!(Ime: ignore wl_shm_pool::WlShmPool);
wayland_client::delegate_noop!(Ime: ignore wl_buffer::WlBuffer);
wayland_client::delegate_noop!(Ime: ignore wl_seat::WlSeat);
wayland_client::delegate_noop!(Ime: ignore wl_callback::WlCallback);
wayland_client::delegate_noop!(Ime: ignore manager::ZwpInputMethodManagerV2);
wayland_client::delegate_noop!(Ime: ignore zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1);
wayland_client::delegate_noop!(Ime: ignore zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1);
wayland_client::delegate_noop!(Ime: ignore ext_session_lock_manager_v1::ExtSessionLockManagerV1);
wayland_client::delegate_noop!(Ime: ignore ext_session_lock_v1::ExtSessionLockV1);

/// A client that is an input method, on a connection of its own.
struct Method {
    conn: Connection,
    queue: EventQueue<Ime>,
    qh: QueueHandle<Ime>,
    ime: Ime,
}

impl Method {
    fn new(desk: &mut Desk) -> Self {
        let conn = Connection::from_socket(desk.join()).expect("wrapping the client socket");
        let queue = conn.new_event_queue::<Ime>();
        let qh = queue.handle();
        conn.display().get_registry(&qh, ());
        let mut method = Self {
            conn,
            queue,
            qh,
            ime: Ime::default(),
        };
        method.pump(desk);
        method
    }

    fn pump(&mut self, desk: &mut Desk) {
        self.conn.display().sync(&self.qh, ());
        self.conn.flush().expect("flushing");
        desk.serve();
        self.queue
            .blocking_dispatch(&mut self.ime)
            .expect("reading");
    }

    /// Become the input method of the seat.
    fn bind(&mut self, desk: &mut Desk) -> method::ZwpInputMethodV2 {
        let manager = self.ime.manager.clone().expect("the global is offered");
        let seat = self.ime.seat.clone().expect("wl_seat bound");
        let object = manager.get_input_method(&seat, &self.qh, ());
        self.pump(desk);
        object
    }

    fn heard(&mut self, desk: &mut Desk) -> Vec<String> {
        self.pump(desk);
        std::mem::take(&mut self.ime.heard)
    }

    fn keys(&mut self, desk: &mut Desk) -> Vec<(u32, bool)> {
        self.pump(desk);
        std::mem::take(&mut self.ime.keys)
    }

    /// A popup surface 100 by 40.
    fn popup(
        &mut self,
        desk: &mut Desk,
        object: &method::ZwpInputMethodV2,
    ) -> (wl_surface::WlSurface, popup::ZwpInputPopupSurfaceV2) {
        let compositor = self.ime.compositor.clone().expect("wl_compositor bound");
        let shm = self.ime.shm.clone().expect("wl_shm bound");
        let surface = compositor.create_surface(&self.qh, ());
        let popup = object.get_input_popup_surface(&surface, &self.qh, ());
        let path = std::env::temp_dir().join(format!(
            "solium-input-method-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)
            .expect("creating a backing file");
        std::fs::remove_file(&path).expect("unlinking it");
        file.set_len(16_000).expect("sizing it");
        let pool = shm.create_pool(file.as_fd(), 16_000, &self.qh, ());
        let buffer = pool.create_buffer(0, 100, 40, 400, wl_shm::Format::Argb8888, &self.qh, ());
        surface.attach(Some(&buffer), 0, 0);
        surface.commit();
        self.pump(desk);
        (surface, popup)
    }
}

/// A desk whose configuration lets programs move the first seat, with an
/// 800 by 600 monitor and a focused window whose text input is returned.
fn desk() -> (
    Desk,
    zwp_text_input_v3::ZwpTextInputV3,
    smithay::desktop::Window,
) {
    let mut desk = Desk::new();
    let output = Output::new(
        "TEST-1".to_owned(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "test".to_owned(),
            model: "test".to_owned(),
        },
    );
    let mode = Mode {
        size: (800, 600).into(),
        refresh: 60_000,
    };
    output.change_current_state(
        Some(mode),
        Some(Transform::Normal),
        Some(Scale::Integer(1)),
        Some((0, 0).into()),
    );
    output.set_preferred(mode);
    desk.state.space.map_output(&output, (0, 0));
    desk.state.declare_seats(Asked {
        programs: true,
        others: Vec::new(),
    });
    let (window, _surface, _xdg) = desk.window();
    desk.state
        .space
        .map_element(window.clone(), (100, 100), false);
    desk.focus(&window);
    desk.keyboard();
    let text_input = desk.text_input();
    (desk, text_input, window)
}

fn key(desk: &mut Desk, code: u32, way: KeyState) {
    crate::input::handle(
        &mut desk.state,
        Rectangle::default(),
        crate::synth::key_event(code, way, 1),
    );
    desk.pump();
}

fn tap(desk: &mut Desk, code: u32) {
    key(desk, code, KeyState::Pressed);
    key(desk, code, KeyState::Released);
}

fn lock(desk: &mut Desk, method: &mut Method) -> ext_session_lock_v1::ExtSessionLockV1 {
    let locks = method.ime.locks.clone().expect("the lock manager bound");
    let lock = locks.lock(&method.qh, ());
    method.pump(desk);
    desk.pump();
    assert!(desk.state.lock.is_some(), "the session did not lock");
    lock
}

/// **An input method is offered only where programs may type for the user.**
#[test]
fn an_input_method_is_not_offered_unless_programs_may_move_the_first_seat() {
    let mut desk = Desk::new();
    let method = Method::new(&mut desk);
    assert!(method.ime.manager.is_none());
}

/// **An input method types into the focused field**: a field enabled before
/// the input method arrived is active at once, with its text and kind; what
/// the input method composes, commits and deletes reaches the field, with the
/// serial the field's commits make; disabled, the field is deactivated.
#[test]
fn an_input_method_types_into_the_focused_field() {
    let (mut desk, text_input, _window) = desk();
    text_input.enable();
    text_input.set_surrounding_text("ab".to_owned(), 2, 2);
    text_input.set_content_type(ContentHint::None, ContentPurpose::Email);
    text_input.commit();
    desk.pump();
    let mut method = Method::new(&mut desk);
    let object = method.bind(&mut desk);
    assert_eq!(
        method.heard(&mut desk),
        ["activate", "surrounding:ab:2:2", "purpose:Email", "done"]
    );
    object.set_preedit_string("ni".to_owned(), 0, 2);
    object.commit(1);
    method.pump(&mut desk);
    desk.pump();
    assert_eq!(desk.heard(), ["preedit:ni:0:2", "done:1"]);
    object.commit_string("你".to_owned());
    object.delete_surrounding_text(1, 0);
    object.commit(1);
    method.pump(&mut desk);
    desk.pump();
    assert_eq!(desk.heard(), ["commit:你", "delete:1:0", "done:1"]);

    text_input.set_surrounding_text("a你".to_owned(), 4, 4);
    text_input.commit();
    desk.pump();
    assert!(
        method
            .heard(&mut desk)
            .contains(&"surrounding:a你:4:4".to_owned())
    );

    text_input.disable();
    text_input.commit();
    desk.pump();
    assert_eq!(method.heard(&mut desk), ["deactivate", "done"]);
}

/// **A second input method is told `unavailable`, and one that dies takes its
/// preedit with it**, after which another may be the input method.
#[test]
fn a_second_input_method_is_unavailable_and_a_dead_one_clears_its_preedit() {
    let (mut desk, text_input, _window) = desk();
    enable(&text_input, (10, 20, 2, 16));
    desk.pump();
    let mut first = Method::new(&mut desk);
    let object = first.bind(&mut desk);
    let mut second = Method::new(&mut desk);
    let _refused = second.bind(&mut desk);
    assert_eq!(second.heard(&mut desk), ["unavailable"]);

    object.set_preedit_string("ni".to_owned(), 0, 2);
    object.commit(1);
    first.pump(&mut desk);
    desk.pump();
    desk.heard();
    drop((object, first));
    desk.serve();
    desk.pump();
    assert_eq!(desk.heard(), ["done:1"]);

    let mut third = Method::new(&mut desk);
    let _object = third.bind(&mut desk);
    assert!(third.heard(&mut desk).contains(&"activate".to_owned()));
}

/// **The popup is drawn at the caret, kept on the monitor, and takes the
/// pointer**, and goes when the field does.
#[test]
fn the_popup_is_at_the_caret_and_takes_the_pointer() {
    let (mut desk, text_input, window) = desk();
    enable(&text_input, (10, 20, 2, 16));
    desk.pump();
    let mut method = Method::new(&mut desk);
    let object = method.bind(&mut desk);
    let (_surface, _popup) = method.popup(&mut desk, &object);
    method.pump(&mut desk);
    let at = desk.state.real_geometry(&window).expect("mapped").loc;
    // Under the caret: at x 10, y 20 + 16 in the window.
    let inside = (at.x + 10 + 50, at.y + 36 + 20);
    assert!(
        desk.state
            .over_input_popup((f64::from(inside.0), f64::from(inside.1)).into())
    );
    assert!(
        !desk
            .state
            .over_input_popup((f64::from(at.x + 5), f64::from(at.y + 5)).into())
    );
    assert_eq!(method.ime.rectangle, Some((0, -16, 2, 16)));

    // At the foot of the monitor there is no room under the caret.
    desk.state
        .space
        .map_element(window.clone(), (750, 550), false);
    desk.pump();
    method.pump(&mut desk);
    let (_, y, _, _) = method.ime.rectangle.expect("told");
    assert_eq!(y, 40, "the popup is over the caret");
    assert!(desk.state.over_input_popup((699.0 + 50.0, 550.0).into()));

    text_input.disable();
    text_input.commit();
    desk.pump();
    assert!(!desk.state.over_input_popup((699.0 + 50.0, 550.0).into()));
}

/// **A grab takes the keys, bindings first, and what it hands back reaches the
/// field once**: not the bindings again, and not the grab again.
#[test]
fn a_grab_takes_the_keys_and_what_it_hands_back_reaches_the_field_once() {
    let (mut desk, text_input, _window) = desk();
    desk.configure(
        "grab",
        "seen = {}; \
         sol.bind('F5', function() seen[#seen + 1] = 'bound' end)",
    );
    enable(&text_input, (10, 20, 2, 16));
    desk.pump();
    let mut method = Method::new(&mut desk);
    let object = method.bind(&mut desk);
    let _grab = object.grab_keyboard(&method.qh, ());
    let keyboards = method.ime.keyboards.clone().expect("virtual keyboards");
    let seat = method.ime.seat.clone().expect("wl_seat bound");
    let forward = keyboards.create_virtual_keyboard(&seat, &method.qh, ());
    method.pump(&mut desk);
    assert_eq!(method.ime.keymaps, 1);
    desk.keys();

    tap(&mut desk, KEY_A);
    assert_eq!(method.keys(&mut desk), [(KEY_A, true), (KEY_A, false)]);
    assert_eq!(desk.keys(), []);

    tap(&mut desk, KEY_F5);
    assert_eq!(desk.seen(), "bound");
    assert_eq!(method.keys(&mut desk), []);
    // A bound key's release reaches the window, as it does with no input
    // method.
    desk.keys();

    forward.key(1, KEY_A, 1);
    forward.key(2, KEY_A, 0);
    forward.key(3, KEY_F5, 1);
    forward.key(4, KEY_F5, 0);
    method.pump(&mut desk);
    desk.pump();
    assert_eq!(
        desk.keys(),
        [
            (KEY_A, true),
            (KEY_A, false),
            (KEY_F5, true),
            (KEY_F5, false)
        ]
    );
    assert_eq!(method.keys(&mut desk), []);
    assert_eq!(desk.seen(), "");

    // With no field, the keys are the window's again.
    text_input.disable();
    text_input.commit();
    desk.pump();
    tap(&mut desk, KEY_A);
    assert_eq!(desk.keys(), [(KEY_A, true), (KEY_A, false)]);
    assert_eq!(method.keys(&mut desk), []);
}

/// **A password never reaches an input method**: its keys go to the field
/// past the grab, and its text is not passed on.
#[test]
fn a_password_field_gives_the_input_method_no_key_and_no_text() {
    let (mut desk, text_input, _window) = desk();
    text_input.enable();
    text_input.set_surrounding_text("hunter2".to_owned(), 7, 7);
    text_input.set_content_type(ContentHint::SensitiveData, ContentPurpose::Password);
    text_input.commit();
    desk.pump();
    let mut method = Method::new(&mut desk);
    let object = method.bind(&mut desk);
    let _grab = object.grab_keyboard(&method.qh, ());
    assert_eq!(
        method.heard(&mut desk),
        ["activate", "purpose:Password", "done"]
    );
    desk.keys();
    tap(&mut desk, KEY_A);
    assert_eq!(method.keys(&mut desk), []);
    assert_eq!(desk.keys(), [(KEY_A, true), (KEY_A, false)]);
}

/// **Nothing of an input method works behind the lock**: it is deactivated,
/// its popup goes, its grab takes no key, and what it commits or hands back is
/// dropped.
#[test]
fn nothing_of_an_input_method_works_behind_the_lock() {
    let (mut desk, text_input, window) = desk();
    enable(&text_input, (10, 20, 2, 16));
    desk.pump();
    let mut method = Method::new(&mut desk);
    let object = method.bind(&mut desk);
    let (_surface, _popup) = method.popup(&mut desk, &object);
    let _grab = object.grab_keyboard(&method.qh, ());
    let keyboards = method.ime.keyboards.clone().expect("virtual keyboards");
    let seat = method.ime.seat.clone().expect("wl_seat bound");
    let forward = keyboards.create_virtual_keyboard(&seat, &method.qh, ());
    method.heard(&mut desk);
    let at = desk.state.real_geometry(&window).expect("mapped").loc;
    let inside = (f64::from(at.x + 60), f64::from(at.y + 56));
    assert!(desk.state.over_input_popup(inside.into()));

    let _lock = lock(&mut desk, &mut method);
    assert_eq!(method.heard(&mut desk), ["deactivate", "done"]);
    assert!(!desk.state.over_input_popup(inside.into()));
    desk.heard();
    desk.keys();
    method.keys(&mut desk);

    tap(&mut desk, KEY_A);
    assert_eq!(method.keys(&mut desk), []);
    object.commit_string("typed".to_owned());
    object.commit(1);
    forward.key(1, KEY_A, 1);
    forward.key(2, KEY_A, 0);
    method.pump(&mut desk);
    desk.state.type_text("typed");
    desk.pump();
    assert_eq!(desk.heard(), Vec::<String>::new());
    assert_eq!(desk.keys(), []);
}

/// **`type_text` commits into a field, and presses keys without one**: any
/// text through text-input; with no field, the keys of the live keymap, with
/// Shift where the character needs it and in the layout that has it.
#[test]
fn type_text_commits_into_a_field_and_presses_keys_without_one() {
    let (mut desk, text_input, _window) = desk();
    enable(&text_input, (10, 20, 2, 16));
    desk.pump();
    desk.heard();
    desk.state.type_text("héllo 世界");
    desk.pump();
    assert_eq!(desk.heard(), ["commit:héllo 世界", "done:1"]);

    text_input.disable();
    text_input.commit();
    desk.pump();
    let keyboard = desk.state.seat.get_keyboard().expect("a keyboard");
    keyboard
        .set_xkb_config(
            &mut desk.state,
            XkbConfig {
                layout: "us,ru",
                ..XkbConfig::default()
            },
        )
        .expect("the keymap compiles");
    desk.pump();
    desk.keys();
    // `й` is on the Q key of the Russian layout; `世` on none.
    desk.state.type_text("aAй世");
    desk.pump();
    assert_eq!(
        desk.keys(),
        [
            (KEY_A, true),
            (KEY_A, false),
            (KEY_SHIFT, true),
            (KEY_A, true),
            (KEY_A, false),
            (KEY_SHIFT, false),
            (KEY_Q, true),
            (KEY_Q, false),
        ]
    );
    let after = keyboard.with_xkb_state(&mut desk.state, |context| {
        context.xkb().lock().map(|xkb| xkb.active_layout().0).ok()
    });
    assert_eq!(after, Some(0), "the layout is put back");
}

/// **`sol.type` types into the focused field, `sol.text_input()` says what it
/// is for, and a field that goes away is told as `"gone"`.**
#[test]
fn a_field_going_away_is_told_as_gone() {
    let (mut desk, text_input, _window) = desk();
    desk.configure(
        "gone",
        "seen = {}; \
         sol.on('text_input', function(field, why) \
             seen[#seen + 1] = why .. ':' .. (field and field.purpose or 'nil') \
         end); \
         sol.bind('F5', function() sol.type('ok') end)",
    );
    text_input.enable();
    text_input.set_content_type(ContentHint::None, ContentPurpose::Number);
    text_input.commit();
    desk.pump();
    assert_eq!(desk.seen(), "field:number");
    desk.heard();
    tap(&mut desk, KEY_F5);
    assert_eq!(desk.heard(), ["commit:ok", "done:1"]);

    text_input.disable();
    text_input.commit();
    desk.pump();
    assert_eq!(desk.seen(), "gone:nil");
    desk.pump();
    assert_eq!(desk.seen(), "", "told once");
}
