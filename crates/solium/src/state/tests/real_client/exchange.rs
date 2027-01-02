//! The clipboard and what is dragged, between a stand-in scene and a client
//! (`crate::exchange`).

use std::io::{Read as _, Write as _};
use std::os::fd::OwnedFd;

use super::*;
use crate::exchange::settle;
use crate::json::Json;
use crate::qml::data::Ask;
use crate::qml::exchange::DragKind;
use crate::scripted::SurfaceId;
use smithay::reexports::calloop::EventLoop;
use wayland_client::protocol::{wl_data_device_manager::DndAction, wl_data_source};

const TEXT: &str = "text/plain;charset=utf-8";

/// What a client was offered on the clipboard and by a drag, and what its own
/// sources were asked for.
#[derive(Debug, Default)]
pub(super) struct Exchanged {
    selection: Option<wl_data_offer::WlDataOffer>,
    dragged: Option<(u32, wl_data_offer::WlDataOffer)>,
    dropped: bool,
    mimes: Vec<String>,
    sends: Vec<(String, OwnedFd)>,
}

impl Exchanged {
    pub(super) fn device(&mut self, event: wl_data_device::Event) {
        match event {
            wl_data_device::Event::DataOffer { .. } => self.mimes.clear(),
            wl_data_device::Event::Selection { id } => self.selection = id,
            wl_data_device::Event::Enter { serial, id, .. } => {
                self.dragged = id.map(|id| (serial, id));
            }
            wl_data_device::Event::Leave if !self.dropped => self.dragged = None,
            wl_data_device::Event::Drop => self.dropped = true,
            _ => {}
        }
    }
}

impl Dispatch<wl_data_offer::WlDataOffer, ()> for Client {
    fn event(
        state: &mut Self,
        _offer: &wl_data_offer::WlDataOffer,
        event: wl_data_offer::Event,
        (): &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wl_data_offer::Event::Offer { mime_type } = event {
            state.exchanged.mimes.push(mime_type);
        }
    }
}

impl Dispatch<wl_data_source::WlDataSource, ()> for Client {
    fn event(
        state: &mut Self,
        _source: &wl_data_source::WlDataSource,
        event: wl_data_source::Event,
        (): &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wl_data_source::Event::Send { mime_type, fd } = event {
            state.exchanged.sends.push((mime_type, fd));
        }
    }
}

/// The surface `shelf`, 200 by 40 in the corner, its scene a stand-in, above
/// one window with the keyboard, whose client has a data device.
fn shelf(fixture: &mut Fixture) -> SurfaceId {
    let (_, window) = one_window(fixture);
    let (_, client_surface) = kept(fixture, &window);
    commit_buffer(&fixture.client, &fixture.qh, &client_surface, 1200, 800);
    let seat = fixture.client.seat.clone().expect("wl_seat bound");
    let _device = fixture
        .client
        .data_devices
        .clone()
        .expect("wl_data_device_manager bound")
        .get_data_device(&seat, &fixture.qh, ());
    pump_all(fixture);
    let surface = window
        .toplevel()
        .map(|toplevel| toplevel.wl_surface().clone());
    fixture
        .state
        .give_keyboard(surface, SERIAL_COUNTER.next_serial());
    let _ = fixture
        .state
        .surfaces
        .declare(crate::scripted::Declaration::for_test(
            "shelf",
            std::path::PathBuf::from("/nonexistent/shelf.qml"),
            crate::scripted::Layer::Top,
            crate::scripted::On::Rect(Rectangle::new((0, 0).into(), (200, 40).into())),
        ));
    let id = fixture.state.surfaces.named("shelf").expect("declared");
    fixture
        .state
        .surfaces
        .get_mut(id)
        .expect("live")
        .stand_in(crate::scripted::Stand::solid());
    pump_all(fixture);
    id
}

/// A scene holds the keyboard.
fn typing(state: &mut Solium, id: SurfaceId) {
    let output = state.space.outputs().next().expect("a monitor").clone();
    state.hosted_keyboard = Some(crate::state::HostedKeyboard {
        surface: id,
        output,
        claims: Vec::new(),
        policy: crate::scripted::KeyPolicy::ExceptClaimed,
        returns_to: None,
    });
}

/// Passes of the loop, with the client heard in between.
fn passes(fixture: &mut Fixture, event_loop: &mut EventLoop<'static, Solium>) {
    for _ in 0..4 {
        settle(&mut fixture.state, &event_loop.handle());
        pump_all(fixture);
        event_loop
            .dispatch(Some(std::time::Duration::ZERO), &mut fixture.state)
            .expect("the loop runs");
    }
    settle(&mut fixture.state, &event_loop.handle());
}

/// A source of the client's offering `mimes`.
fn source(fixture: &Fixture, mimes: &[&str]) -> wl_data_source::WlDataSource {
    let source = fixture
        .client
        .data_devices
        .as_ref()
        .expect("wl_data_device_manager bound")
        .create_data_source(&fixture.qh, ());
    for mime in mimes {
        source.offer((*mime).to_owned());
    }
    source
}

/// Answer everything the client's sources were asked for.
fn answer(fixture: &mut Fixture, with: impl Fn(&str) -> &'static str) -> usize {
    let sends = std::mem::take(&mut fixture.client.exchanged.sends);
    let asked = sends.len();
    for (mime, fd) in sends {
        std::fs::File::from(fd)
            .write_all(with(&mime).as_bytes())
            .expect("writing what was asked for");
    }
    asked
}

/// **What an application copied is in a scene's clipboard before it pastes**:
/// asked for once a scene has the keyboard and not before, read without the
/// loop waiting, and too long a text is left out; what a scene copied
/// meanwhile stays.
#[test]
fn what_an_application_copied_is_in_a_scenes_clipboard_before_it_pastes() {
    fx2_fixture!(fixture, "exchange-in");
    let mut event_loop = EventLoop::<Solium>::try_new().expect("an event loop");
    let id = shelf(&mut fixture);
    let seat = fixture.client.seat.clone().expect("wl_seat bound");
    let device = fixture
        .client
        .data_devices
        .clone()
        .expect("bound")
        .get_data_device(&seat, &fixture.qh, ());
    let copied = source(&fixture, &["text/plain", TEXT, "image/png"]);
    device.set_selection(Some(&copied), 0);
    passes(&mut fixture, &mut event_loop);
    assert_eq!(
        answer(&mut fixture, |_| ""),
        0,
        "no scene has the keyboard, so nothing was asked of the application"
    );
    typing(&mut fixture.state, id);
    passes(&mut fixture, &mut event_loop);
    let asked: Vec<String> = fixture
        .client
        .exchanged
        .sends
        .iter()
        .map(|(mime, _)| mime.clone())
        .collect();
    assert_eq!(asked, [TEXT]);
    answer(&mut fixture, |_| "скопировано");
    passes(&mut fixture, &mut event_loop);
    assert_eq!(fixture.state.exchange.qt.0.as_deref(), Some("скопировано"));
    passes(&mut fixture, &mut event_loop);
    assert_eq!(answer(&mut fixture, |_| ""), 0, "asked once");
    fixture.state.exchange.max_text = 4;
    let longer = source(&fixture, &[TEXT]);
    device.set_selection(Some(&longer), 0);
    passes(&mut fixture, &mut event_loop);
    answer(&mut fixture, |_| "12345");
    passes(&mut fixture, &mut event_loop);
    assert_eq!(fixture.state.exchange.qt.0, None);
}

/// **What a scene copied is pasted into an application**, as the
/// compositor's own selection.
#[test]
fn what_a_scene_copied_is_pasted_into_an_application() {
    fx2_fixture!(fixture, "exchange-out");
    let mut event_loop = EventLoop::<Solium>::try_new().expect("an event loop");
    let _ = shelf(&mut fixture);
    fixture.state.exchange.qt.1 = Some("из сцены".to_owned());
    passes(&mut fixture, &mut event_loop);
    let offer = fixture
        .client
        .exchanged
        .selection
        .clone()
        .expect("the clipboard is offered");
    assert!(
        fixture
            .client
            .exchanged
            .mimes
            .iter()
            .any(|mime| mime == TEXT)
    );
    let (mut reader, writer) = std::io::pipe().expect("a pipe");
    offer.receive(TEXT.to_owned(), writer.as_fd());
    drop(writer);
    passes(&mut fixture, &mut event_loop);
    let mut read = String::new();
    reader.read_to_string(&mut read).expect("the transfer ends");
    assert_eq!(read, "из сцены");
}

/// **Nothing of the clipboard is behind the lock**: Qt's is emptied as the
/// session locks, filled again after it, and a copy made behind the lock is
/// not the session's.
#[test]
fn nothing_of_the_clipboard_is_behind_the_lock() {
    fx2_fixture!(fixture, "exchange-lock");
    let mut event_loop = EventLoop::<Solium>::try_new().expect("an event loop");
    let id = shelf(&mut fixture);
    typing(&mut fixture.state, id);
    fixture.state.exchange.qt = (Some("ours".to_owned()), Some("ours".to_owned()));
    passes(&mut fixture, &mut event_loop);
    fixture.state.lock_natively();
    assert_eq!(fixture.state.exchange.qt.0, None);
    fixture.state.exchange.qt.1 = Some("typed at the lock".to_owned());
    typing(&mut fixture.state, id);
    passes(&mut fixture, &mut event_loop);
    assert_eq!(fixture.state.exchange.qt, (None, None));
    fixture.state.lock = None;
    typing(&mut fixture.state, id);
    passes(&mut fixture, &mut event_loop);
    assert_eq!(fixture.state.exchange.qt.0.as_deref(), Some("ours"));
}

/// **A file dragged out of an application is dropped in a scene**: over its
/// `DropArea` the scene is told and no application is, the files and the text
/// are asked for once, and the drop waits for them.
#[test]
fn a_file_dragged_out_of_an_application_is_dropped_in_a_scene() {
    use smithay::wayland::selection::data_device::ClientDndGrabHandler;
    use wayland_client::Proxy as _;
    fx2_fixture!(fixture, "exchange-drop");
    let mut event_loop = EventLoop::<Solium>::try_new().expect("an event loop");
    let id = shelf(&mut fixture);
    let asked = source(&fixture, &["text/uri-list", TEXT, "image/png"]);
    pump_all(&mut fixture);
    let client = fixture.opened[0]
        .0
        .toplevel()
        .and_then(|toplevel| toplevel.wl_surface().client())
        .expect("the window's client");
    let source = client
        .object_from_protocol_id(&fixture.display.handle(), asked.id().protocol_id())
        .expect("the compositor's own of it");
    let seat = fixture.state.seat.clone();
    ClientDndGrabHandler::started(&mut fixture.state, Some(source), None, seat.clone());
    let window = Point::from((600.0, 400.0));
    let on_shelf = Point::from((100.0, 20.0));
    let under = |state: &mut Solium, at| {
        let under = state.surface_under(at);
        state.drag_over(at, under).is_some()
    };
    assert!(under(&mut fixture.state, window));
    assert!(
        !under(&mut fixture.state, on_shelf),
        "the shelf takes the press there, drop or no drop"
    );
    let stand = |fixture: &mut Fixture| {
        fixture
            .state
            .surfaces
            .get_mut(id)
            .and_then(crate::scripted::Surface::stand_mut)
            .map(|stand| (std::mem::take(&mut stand.drags), &mut stand.takes_drop))
            .map(|(drags, takes)| {
                *takes = true;
                drags
            })
            .expect("a stand-in")
    };
    assert!(stand(&mut fixture).is_empty(), "nothing there takes a drop");
    for _ in 0..3 {
        assert!(!under(&mut fixture.state, on_shelf));
    }
    let told = stand(&mut fixture);
    assert_eq!(told.len(), 3);
    assert!(told.iter().all(|(kind, _)| *kind == DragKind::Over));
    passes(&mut fixture, &mut event_loop);
    assert_eq!(
        fixture.client.exchanged.sends.len(),
        2,
        "its files and its text, once each"
    );
    ClientDndGrabHandler::dropped(&mut fixture.state, None, false, seat);
    passes(&mut fixture, &mut event_loop);
    assert!(
        stand(&mut fixture).is_empty(),
        "the drop waits for the data"
    );
    answer(&mut fixture, |mime| {
        if mime == "text/uri-list" {
            "file:///a\r\n"
        } else {
            "a"
        }
    });
    passes(&mut fixture, &mut event_loop);
    let told = stand(&mut fixture);
    assert_eq!(told.len(), 1);
    assert_eq!(told[0].0, DragKind::Drop);
    assert_eq!(told[0].1.uris.as_deref(), Some("file:///a\r\n"));
    assert_eq!(told[0].1.text.as_deref(), Some("a"));
    assert!(!fixture.state.exchange.dragging());
}

/// **A file dragged out of a scene is dropped on an application**: the press
/// the scene had is its no longer, the window under the pointer is offered
/// the file, is given it as it asks, and the scene hears how it went.
#[test]
fn a_file_dragged_out_of_a_scene_is_dropped_on_an_application() {
    use smithay::backend::input::ButtonState;
    fx2_fixture!(fixture, "exchange-drag");
    let mut event_loop = EventLoop::<Solium>::try_new().expect("an event loop");
    let _ = shelf(&mut fixture);
    let ask = |id| Ask {
        id,
        monitor: String::new(),
        action: "solium:drag".to_owned(),
        data: Json::parse(r#"{"uris":["file:///a"],"text":"a"}"#).expect("JSON"),
    };
    let heard = |state: &mut Solium| {
        let heard = std::cell::RefCell::new(Vec::new());
        state.data.tell(
            |_, _| true,
            |id, outcome| {
                heard
                    .borrow_mut()
                    .push((id, outcome.ok().flatten().map(str::to_owned)));
            },
        );
        heard.into_inner()
    };
    assert!(fixture.state.scene_drags(&ask(1)));
    assert_eq!(heard(&mut fixture.state), [(1, None)], "nothing is pressed");

    let region = crate::monitor::union(&fixture.state.space).expect("a monitor");
    move_pointer(&mut fixture.state, (50.0, 15.0), 1);
    crate::synth::send_button(&mut fixture.state, region, 0x110, ButtonState::Pressed, 2);
    assert!(fixture.state.scene_press.is_some());
    assert!(fixture.state.scene_drags(&ask(2)));
    assert!(fixture.state.scene_press.is_none());
    move_pointer(&mut fixture.state, (600.0, 400.0), 3);
    move_pointer(&mut fixture.state, (610.0, 400.0), 4);
    passes(&mut fixture, &mut event_loop);
    let (serial, offer) = fixture
        .client
        .exchanged
        .dragged
        .clone()
        .expect("the window is offered the drag");
    assert_eq!(fixture.client.exchanged.mimes[0], "text/uri-list");
    offer.accept(serial, Some("text/uri-list".to_owned()));
    offer.set_actions(DndAction::Copy, DndAction::Copy);
    passes(&mut fixture, &mut event_loop);
    crate::synth::send_button(&mut fixture.state, region, 0x110, ButtonState::Released, 5);
    passes(&mut fixture, &mut event_loop);
    assert!(fixture.client.exchanged.dropped);
    assert_eq!(heard(&mut fixture.state), [], "it is not read yet");
    let (mut reader, writer) = std::io::pipe().expect("a pipe");
    offer.receive("text/uri-list".to_owned(), writer.as_fd());
    drop(writer);
    offer.finish();
    passes(&mut fixture, &mut event_loop);
    let mut read = String::new();
    reader.read_to_string(&mut read).expect("the transfer ends");
    assert_eq!(read, "file:///a\r\n");
    assert_eq!(
        heard(&mut fixture.state),
        [(2, Some("\"copy\"".to_owned()))]
    );
}

/// **A touchpad's pinch is the scene's it began over**, and an application
/// under nothing of the shell's leaves it nobody's.
#[test]
fn a_touchpad_pinch_is_the_scenes_it_began_over() {
    use crate::qml::exchange::Pinch;
    fx2_fixture!(fixture, "exchange-pinch");
    let id = shelf(&mut fixture);
    let mut pinched = |at| {
        move_pointer(&mut fixture.state, at, 1);
        fixture.state.scene_pinch(Pinch::Begin, 2);
        for scale in [1.5, 3.0] {
            let degrees = 1.0;
            fixture
                .state
                .scene_pinch(Pinch::Update { scale, degrees }, 0);
        }
        move_pointer(&mut fixture.state, (600.0, 400.0), 1);
        fixture.state.scene_pinch(Pinch::End, 0);
        fixture.state.scene_pinch(Pinch::End, 0);
        fixture
            .state
            .surfaces
            .get_mut(id)
            .and_then(crate::scripted::Surface::stand_mut)
            .map(|stand| std::mem::take(&mut stand.pinches))
            .expect("a stand-in")
    };
    let degrees = 1.0;
    assert_eq!(
        pinched((50.0, 15.0)),
        [
            Pinch::Begin,
            Pinch::Update {
                scale: 1.5,
                degrees
            },
            Pinch::Update {
                scale: 2.0,
                degrees
            },
            Pinch::End
        ]
    );
    assert_eq!(pinched((600.0, 400.0)), []);
}
