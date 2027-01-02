//! The desktop, over Wayland: a picture of a monitor, a virtual pointer and
//! keyboard, and the windows there are.

use std::io::{Read as _, Seek as _, SeekFrom};
use std::os::fd::AsFd as _;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy as _, QueueHandle, WEnum, delegate_noop,
    event_created_child,
    globals::{BindError, GlobalList, GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer, wl_keyboard, wl_output, wl_pointer, wl_registry, wl_seat, wl_shm, wl_shm_pool,
    },
};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
    zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1,
    zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
};
use wayland_protocols_wlr::{
    foreign_toplevel::v1::client::{
        zwlr_foreign_toplevel_handle_v1::{self as toplevel, ZwlrForeignToplevelHandleV1},
        zwlr_foreign_toplevel_manager_v1::{self as toplevels, ZwlrForeignToplevelManagerV1},
    },
    screencopy::v1::client::{
        zwlr_screencopy_frame_v1::{self as frame, ZwlrScreencopyFrameV1},
        zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
    },
    virtual_pointer::v1::client::{
        zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1,
        zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1,
    },
};

use crate::keys;
use crate::picture::Picture;

/// How far a wheel's notch scrolls, in Wayland's units, as libinput has it.
const NOTCH: f64 = 15.0;
/// How many steps a drag is moved in, and how long each takes.
const DRAG_STEPS: u32 = 24;
const DRAG_STEP: Duration = Duration::from_millis(8);

/// A monitor.
#[derive(Debug)]
struct Monitor {
    output: wl_output::WlOutput,
    name: String,
    pointer: ZwlrVirtualPointerV1,
}

/// A window, as its compositor lists it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Window {
    pub(crate) id: u64,
    pub(crate) title: String,
    pub(crate) app: String,
    pub(crate) focused: bool,
    pub(crate) minimized: bool,
}

#[derive(Debug, Default)]
struct Listed {
    windows: Vec<(ZwlrForeignToplevelHandleV1, Window)>,
    last: u64,
}

type Windows = Arc<Mutex<Listed>>;

fn lock(windows: &Windows) -> std::sync::MutexGuard<'_, Listed> {
    windows.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the events of the picture's queue have said.
#[derive(Debug, Default)]
struct Heard {
    names: Vec<(wl_output::WlOutput, String)>,
    seats: Vec<(wl_seat::WlSeat, String)>,
    /// The buffer a capture wants: format, width, height and stride.
    wants: Option<(wl_shm::Format, u32, u32, u32)>,
    upside_down: bool,
    done: Option<bool>,
}

/// Where a program moves things: see [`Desktop::connect`].
#[derive(Debug)]
pub(crate) struct Desktop {
    queue: EventQueue<Heard>,
    heard: Heard,
    shm: wl_shm::WlShm,
    copier: ZwlrScreencopyManagerV1,
    monitors: Vec<Monitor>,
    /// Buttons and the wheel, which are of no monitor.
    hand: ZwlrVirtualPointerV1,
    keyboards: ZwpVirtualKeyboardManagerV1,
    seat: wl_seat::WlSeat,
    windows: Windows,
    lists_windows: bool,
    started: Instant,
    /// When the last thing was done.
    acted: Option<Instant>,
}

fn missing(what: &str) -> impl Fn(BindError) -> String + '_ {
    move |_| format!("the compositor does not offer {what}")
}

/// The seat called `wanted`, or the first.
fn seat_of(heard: &Heard, wanted: Option<&str>) -> Result<wl_seat::WlSeat, String> {
    let Some(wanted) = wanted else {
        return heard
            .seats
            .first()
            .map(|(seat, _)| seat.clone())
            .ok_or_else(|| "the session has no seat".to_owned());
    };
    heard
        .seats
        .iter()
        .find(|(_, name)| name == wanted)
        .map(|(seat, _)| seat.clone())
        .ok_or_else(|| {
            let names: Vec<&str> = heard.seats.iter().map(|(_, name)| name.as_str()).collect();
            format!("no seat is called {wanted:?}; there are {names:?}")
        })
}

impl Desktop {
    /// On the seat called `seat`, or the one the compositor gives a program
    /// that names none of its own.
    pub(crate) fn connect(seat: Option<&str>) -> Result<Self, String> {
        let conn = Connection::connect_to_env()
            .map_err(|err| format!("no Wayland session to work in: {err}"))?;
        let (globals, mut queue) = registry_queue_init::<Heard>(&conn)
            .map_err(|err| format!("the session did not answer: {err}"))?;
        let qh = queue.handle();
        let mut heard = Heard::default();
        let refused = "a virtual pointer and keyboard. In Solium, give a seat \
                       `programs = true` in `seats` of config.lua";
        let pointers: ZwlrVirtualPointerManagerV1 =
            globals.bind(&qh, 1..=2, ()).map_err(missing(refused))?;
        let keyboards: ZwpVirtualKeyboardManagerV1 =
            globals.bind(&qh, 1..=1, ()).map_err(missing(refused))?;
        let shm = globals
            .bind(&qh, 1..=1, ())
            .map_err(missing("shared memory"))?;
        let copier = globals
            .bind(&qh, 1..=3, ())
            .map_err(missing("a picture of the screen (wlr-screencopy)"))?;
        let outputs = bound::<wl_output::WlOutput>(&globals, &qh, 4);
        bound::<wl_seat::WlSeat>(&globals, &qh, 5);
        // The names, which come after the binding.
        queue
            .roundtrip(&mut heard)
            .map_err(|err| format!("the session went away: {err}"))?;
        let seat = seat_of(&heard, seat)?;
        let hand = pointers.create_virtual_pointer(Some(&seat), &qh, ());
        let monitors = outputs
            .into_iter()
            .enumerate()
            .map(|(index, output)| {
                let name = heard
                    .names
                    .iter()
                    .find(|(each, _)| *each == output)
                    .map_or_else(|| format!("{index}"), |(_, name)| name.clone());
                let pointer = if pointers.version() >= 2 {
                    pointers.create_virtual_pointer_with_output(Some(&seat), Some(&output), &qh, ())
                } else {
                    pointers.create_virtual_pointer(Some(&seat), &qh, ())
                };
                Monitor {
                    output,
                    name,
                    pointer,
                }
            })
            .collect();
        let windows = Windows::default();
        let lists_windows = follow(&conn, &globals, &windows);
        let mut desktop = Self {
            queue,
            heard,
            shm,
            copier,
            monitors,
            hand,
            keyboards,
            seat,
            windows,
            lists_windows,
            started: Instant::now(),
            acted: None,
        };
        desktop.settle()?;
        Ok(desktop)
    }

    /// Everything asked so far has been done.
    fn settle(&mut self) -> Result<(), String> {
        self.queue
            .roundtrip(&mut self.heard)
            .map(|_| ())
            .map_err(|err| format!("the session went away: {err}"))
    }

    fn acts(&mut self) -> Result<(), String> {
        self.settle()?;
        self.acted = Some(Instant::now());
        Ok(())
    }

    fn time(&self) -> u32 {
        u32::try_from(self.started.elapsed().as_millis()).unwrap_or(u32::MAX)
    }

    /// The monitors' names, in order.
    pub(crate) fn monitors(&self) -> Vec<&str> {
        self.monitors
            .iter()
            .map(|monitor| monitor.name.as_str())
            .collect()
    }

    /// A picture of a monitor, `after` the last thing done at the soonest, so
    /// it shows what that did.
    pub(crate) fn picture(&mut self, monitor: usize, after: Duration) -> Result<Picture, String> {
        if let Some(acted) = self.acted.take() {
            std::thread::sleep(after.saturating_sub(acted.elapsed()));
        }
        let output = self
            .monitors
            .get(monitor)
            .map(|monitor| monitor.output.clone())
            .ok_or("there is no such monitor")?;
        let qh = self.queue.handle();
        self.heard.wants = None;
        self.heard.done = None;
        self.heard.upside_down = false;
        let frame = self.copier.capture_output(1, &output, &qh, ());
        self.settle()?;
        let Some((format, width, height, stride)) = self.heard.wants else {
            frame.destroy();
            return Err("the screen cannot be captured now".to_owned());
        };
        let size = u64::from(stride) * u64::from(height);
        let bytes = i32::try_from(size).map_err(|_| "that monitor is too large".to_owned())?;
        let mut file = scratch().map_err(|err| format!("no memory for the picture: {err}"))?;
        file.set_len(size)
            .map_err(|err| format!("no memory for the picture: {err}"))?;
        let pool = self.shm.create_pool(file.as_fd(), bytes, &qh, ());
        let side = |side: u32| i32::try_from(side).unwrap_or(i32::MAX);
        let buffer =
            pool.create_buffer(0, side(width), side(height), side(stride), format, &qh, ());
        frame.copy(&buffer);
        let mut gone = Ok(());
        while self.heard.done.is_none() && gone.is_ok() {
            gone = self
                .queue
                .blocking_dispatch(&mut self.heard)
                .map(|_| ())
                .map_err(|err| format!("the session went away: {err}"));
        }
        buffer.destroy();
        pool.destroy();
        frame.destroy();
        gone?;
        if self.heard.done != Some(true) {
            return Err("the screen cannot be captured now".to_owned());
        }
        let mut raw = Vec::new();
        file.seek(SeekFrom::Start(0))
            .and_then(|_| file.read_to_end(&mut raw))
            .map_err(|err| format!("the picture could not be read: {err}"))?;
        pixels(
            &raw,
            (format, width, height, stride),
            self.heard.upside_down,
        )
    }

    /// The pointer to `at` of a monitor `of` wide and high.
    pub(crate) fn point(
        &mut self,
        monitor: usize,
        at: (u32, u32),
        of: (u32, u32),
    ) -> Result<(), String> {
        let time = self.time();
        let monitor = self
            .monitors
            .get(monitor)
            .ok_or("there is no such monitor")?;
        monitor
            .pointer
            .motion_absolute(time, at.0, at.1, of.0, of.1);
        monitor.pointer.frame();
        self.acts()
    }

    pub(crate) fn button(&mut self, button: u32, down: bool) -> Result<(), String> {
        let state = if down {
            wl_pointer::ButtonState::Pressed
        } else {
            wl_pointer::ButtonState::Released
        };
        self.hand.button(self.time(), button, state);
        self.hand.frame();
        self.acts()
    }

    /// From one place of a monitor to another with the left button down.
    pub(crate) fn drag(
        &mut self,
        monitor: usize,
        from: (u32, u32),
        to: (u32, u32),
        of: (u32, u32),
        button: u32,
    ) -> Result<(), String> {
        self.point(monitor, from, of)?;
        self.button(button, true)?;
        let between = |from: u32, to: u32, step: u32| {
            let way = i64::from(to) - i64::from(from);
            let at = i64::from(from) + way * i64::from(step) / i64::from(DRAG_STEPS);
            u32::try_from(at).unwrap_or(from)
        };
        let mut moved = Ok(());
        for step in 1..=DRAG_STEPS {
            std::thread::sleep(DRAG_STEP);
            let at = (between(from.0, to.0, step), between(from.1, to.1, step));
            moved = self.point(monitor, at, of);
            if moved.is_err() {
                break;
            }
        }
        // Let go whatever happened on the way.
        self.button(button, false)?;
        moved
    }

    /// The wheel, by notches right and down.
    pub(crate) fn scroll(&mut self, right: i32, down: i32) -> Result<(), String> {
        for (axis, notches) in [
            (wl_pointer::Axis::HorizontalScroll, right),
            (wl_pointer::Axis::VerticalScroll, down),
        ] {
            let way = notches.signum();
            for _ in 0..notches.unsigned_abs() {
                self.hand.axis_source(wl_pointer::AxisSource::Wheel);
                self.hand
                    .axis_discrete(self.time(), axis, NOTCH * f64::from(way), way);
                self.hand.frame();
                self.settle()?;
            }
        }
        self.acts()
    }

    /// A keyboard with this keymap, for as long as `run` takes.
    fn with_keyboard(
        &mut self,
        keymap: &str,
        run: impl FnOnce(&mut Self, &ZwpVirtualKeyboardV1) -> Result<(), String>,
    ) -> Result<(), String> {
        use std::io::Write as _;
        let qh = self.queue.handle();
        let mut file = scratch().map_err(|err| format!("no memory for the keys: {err}"))?;
        file.write_all(keymap.as_bytes())
            .and_then(|()| file.write_all(&[0]))
            .map_err(|err| format!("no memory for the keys: {err}"))?;
        let size = u32::try_from(keymap.len() + 1).map_err(|_| "too many keys".to_owned())?;
        let keyboard = self.keyboards.create_virtual_keyboard(&self.seat, &qh, ());
        keyboard.keymap(wl_keyboard::KeymapFormat::XkbV1 as u32, file.as_fd(), size);
        let ran = self.settle().and_then(|()| run(self, &keyboard));
        // What it still holds comes up with it.
        keyboard.destroy();
        self.acts()?;
        ran
    }

    /// Types a text as it is, `pause` after each key.
    pub(crate) fn types(&mut self, text: &str, pause: Duration) -> Result<(), String> {
        for (keymap, presses) in keys::text(text) {
            self.with_keyboard(&keymap, |desktop, keyboard| {
                for (code, down) in presses {
                    keyboard.key(desktop.time(), code, u32::from(down));
                    if !down {
                        desktop.settle()?;
                        std::thread::sleep(pause);
                    }
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    /// A combination held for `held`, with `during` done meanwhile.
    pub(crate) fn holding(
        &mut self,
        combo: &str,
        held: Duration,
        during: impl FnOnce(&mut Self) -> Result<(), String>,
    ) -> Result<(), String> {
        let (keymap, order) = keys::combination(combo)?;
        self.with_keyboard(&keymap, |desktop, keyboard| {
            for code in &order {
                keyboard.key(desktop.time(), *code, 1);
            }
            desktop.settle()?;
            let done = during(desktop);
            std::thread::sleep(held);
            for code in order.iter().rev() {
                keyboard.key(desktop.time(), *code, 0);
            }
            done
        })
    }

    /// The windows, when the compositor lists them.
    pub(crate) fn windows(&self) -> Option<Vec<Window>> {
        self.lists_windows.then(|| {
            lock(&self.windows)
                .windows
                .iter()
                .map(|(_, window)| window.clone())
                .collect()
        })
    }

    /// Brings a window to the front, and gives this seat's keyboard to it.
    pub(crate) fn focus(&mut self, id: u64) -> Result<(), String> {
        let handle = lock(&self.windows)
            .windows
            .iter()
            .find(|(_, window)| window.id == id)
            .map(|(handle, _)| handle.clone())
            .ok_or_else(|| format!("no window has the id {id}"))?;
        handle.activate(&self.seat);
        self.acts()
    }
}

/// Every global of a kind.
fn bound<I>(globals: &GlobalList, qh: &QueueHandle<Heard>, version: u32) -> Vec<I>
where
    I: wayland_client::Proxy + 'static,
    Heard: Dispatch<I, ()>,
{
    globals.contents().with_list(|list| {
        list.iter()
            .filter(|global| global.interface == I::interface().name)
            .map(|global| {
                globals
                    .registry()
                    .bind(global.name, global.version.min(version), qh, ())
            })
            .collect()
    })
}

/// Follows the windows on a thread of their own, so a title that changes
/// while the agent thinks is read, and not left to fill the socket.
fn follow(conn: &Connection, globals: &GlobalList, windows: &Windows) -> bool {
    let mut queue = conn.new_event_queue::<Follower>();
    let manager = globals.bind::<ZwlrForeignToplevelManagerV1, _, _>(&queue.handle(), 1..=3, ());
    if manager.is_err() {
        return false;
    }
    let mut follower = Follower(windows.clone());
    // The ones there are now, and what they are called.
    for _ in 0..2 {
        if queue.roundtrip(&mut follower).is_err() {
            return false;
        }
    }
    std::thread::spawn(move || while queue.blocking_dispatch(&mut follower).is_ok() {});
    true
}

/// A file of nobody else's, gone from the folder it was made in.
fn scratch() -> std::io::Result<std::fs::File> {
    let folder = std::env::var_os("XDG_RUNTIME_DIR")
        .map_or_else(std::env::temp_dir, std::path::PathBuf::from);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let path = folder.join(format!("solium-mcp-{}-{now}", std::process::id()));
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)?;
    std::fs::remove_file(&path)?;
    Ok(file)
}

/// A buffer as a picture.
/// `tests::a_buffer_is_read_by_its_format_its_stride_and_its_way_up`.
fn pixels(
    raw: &[u8],
    (format, width, height, stride): (wl_shm::Format, u32, u32, u32),
    upside_down: bool,
) -> Result<Picture, String> {
    use wl_shm::Format;
    let order = match format {
        Format::Xrgb8888 | Format::Argb8888 => [2, 1, 0],
        Format::Xbgr8888 | Format::Abgr8888 => [0, 1, 2],
        other => return Err(format!("a picture in {other:?}, which is not read")),
    };
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 3);
    for row in 0..height {
        let row = if upside_down { height - 1 - row } else { row };
        let from = row as usize * stride as usize;
        let line = raw
            .get(from..from + width as usize * 4)
            .ok_or("the picture is shorter than it says")?;
        for pixel in line.as_chunks::<4>().0 {
            pixels.extend(order.map(|at: usize| pixel.get(at).copied().unwrap_or(0)));
        }
    }
    Ok(Picture {
        width,
        height,
        pixels,
    })
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Heard {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_output::WlOutput, ()> for Heard {
    fn event(
        heard: &mut Self,
        output: &wl_output::WlOutput,
        event: wl_output::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = event {
            heard.names.push((output.clone(), name));
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for Heard {
    fn event(
        heard: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Name { name } = event {
            heard.seats.push((seat.clone(), name));
        }
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, ()> for Heard {
    fn event(
        heard: &mut Self,
        _: &ZwlrScreencopyFrameV1,
        event: frame::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            frame::Event::Buffer {
                format: WEnum::Value(format),
                width,
                height,
                stride,
            } => heard.wants = Some((format, width, height, stride)),
            frame::Event::Flags {
                flags: WEnum::Value(flags),
            } => heard.upside_down = flags.contains(frame::Flags::YInvert),
            frame::Event::Ready { .. } => heard.done = Some(true),
            frame::Event::Failed => heard.done = Some(false),
            _ => {}
        }
    }
}

delegate_noop!(Heard: ignore wl_shm::WlShm);
delegate_noop!(Heard: ignore wl_shm_pool::WlShmPool);
delegate_noop!(Heard: ignore wl_buffer::WlBuffer);
delegate_noop!(Heard: ignore ZwlrScreencopyManagerV1);
delegate_noop!(Heard: ignore ZwlrVirtualPointerManagerV1);
delegate_noop!(Heard: ignore ZwlrVirtualPointerV1);
delegate_noop!(Heard: ignore ZwpVirtualKeyboardManagerV1);
delegate_noop!(Heard: ignore ZwpVirtualKeyboardV1);

/// Who keeps the list of windows.
struct Follower(Windows);

impl Dispatch<ZwlrForeignToplevelManagerV1, ()> for Follower {
    fn event(
        follower: &mut Self,
        _: &ZwlrForeignToplevelManagerV1,
        event: toplevels::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let toplevels::Event::Toplevel { toplevel } = event {
            let mut listed = lock(&follower.0);
            listed.last += 1;
            let window = Window {
                id: listed.last,
                ..Window::default()
            };
            listed.windows.push((toplevel, window));
        }
    }

    event_created_child!(Follower, ZwlrForeignToplevelManagerV1, [
        toplevels::EVT_TOPLEVEL_OPCODE => (ZwlrForeignToplevelHandleV1, ()),
    ]);
}

impl Dispatch<ZwlrForeignToplevelHandleV1, ()> for Follower {
    fn event(
        follower: &mut Self,
        handle: &ZwlrForeignToplevelHandleV1,
        event: toplevel::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let mut listed = lock(&follower.0);
        let Some(at) = listed.windows.iter().position(|(each, _)| each == handle) else {
            return;
        };
        if matches!(event, toplevel::Event::Closed) {
            listed.windows.remove(at);
            handle.destroy();
            return;
        }
        let Some((_, window)) = listed.windows.get_mut(at) else {
            return;
        };
        match event {
            toplevel::Event::Title { title } => window.title = title,
            toplevel::Event::AppId { app_id } => window.app = app_id,
            toplevel::Event::State { state } => {
                let has = |wanted: toplevel::State| {
                    state
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .any(|each| u32::from_ne_bytes(*each) == wanted as u32)
                };
                window.focused = has(toplevel::State::Activated);
                window.minimized = has(toplevel::State::Minimized);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_buffer_is_read_by_its_format_its_stride_and_its_way_up() {
        // Two rows of one pixel, four bytes of padding after each.
        let raw = [1, 2, 3, 0, 9, 9, 9, 9, 4, 5, 6, 0, 9, 9, 9, 9];
        let of = |format, upside_down| {
            pixels(&raw, (format, 1, 2, 8), upside_down).map(|picture| picture.pixels)
        };
        assert_eq!(
            of(wl_shm::Format::Xrgb8888, false),
            Ok(vec![3, 2, 1, 6, 5, 4])
        );
        assert_eq!(
            of(wl_shm::Format::Xbgr8888, true),
            Ok(vec![4, 5, 6, 1, 2, 3])
        );
        assert!(of(wl_shm::Format::Nv12, false).is_err());
        assert!(pixels(&raw, (wl_shm::Format::Xrgb8888, 1, 3, 8), false).is_err());
    }
}
