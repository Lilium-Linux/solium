//! What a scene's `Thumbnail { find }` looks for in the window it pictures
//! (`crate::find`): when it is looked for, and who is told.
//!
//! Nothing of it is waited for. The window's picture is copied in one frame
//! and read in the next, where what was found before is looked at again,
//! which is a handful of sums; only when it is not there any more is the whole
//! of it looked through, on a thread of its own, a window at a time. A window
//! that has not drawn is not copied at all.

use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::gles::{GlesMapping, GlesRenderer};
use smithay::backend::renderer::{Bind as _, ExportMem as _, Texture as _};
use smithay::utils::{Physical, Rectangle, Size};

use super::Solium;
use crate::find::{Found, Sought, find, still};
use crate::keyed::Inputs;
use crate::stillness::Ringing as _;
use crate::thumbnail::{Shower, Subject};

/// How much longer each time it waits that it found nothing, and how many
/// times over at most.
const SLOWER: u32 = 2;
const SLOWEST: u32 = 32;

/// One item's.
#[derive(Debug)]
struct Look {
    shower: Shower,
    window: u64,
    /// What it looks for, and the revision of that.
    sought: Option<Arc<Sought>>,
    revision: u64,
    /// At least this long from one look to the next, this many times over
    /// while it finds nothing.
    every: Duration,
    times: u32,
    next: Instant,
    /// What the window's picture was drawn from when it was last looked
    /// through, and where it was found in it.
    seen: Option<Inputs>,
    found: Vec<Found>,
    step: Step,
}

#[derive(Debug)]
enum Step {
    Still,
    /// Copied by the GPU, and read a frame later.
    Copied(GlesMapping, Size<i32, Physical>, f64),
    /// With the thread, under this number.
    Sent(u64, f64),
}

impl Look {
    fn new(shower: Shower) -> Self {
        Self {
            shower,
            window: 0,
            sought: None,
            revision: 0,
            every: Duration::ZERO,
            times: 1,
            next: Instant::now(),
            seen: None,
            found: Vec::new(),
            step: Step::Still,
        }
    }

    /// What it looks for changed, or the window it looks in did.
    fn begin(&mut self, window: u64, item: &crate::qml::region::Sought) {
        self.every = item.every;
        if self.window == window && self.revision == item.revision {
            return;
        }
        self.window = window;
        self.revision = item.revision;
        self.sought = Sought::new(&item.pixels).map(Arc::new);
        self.times = 1;
        self.next = Instant::now();
        self.seen = None;
        self.step = Step::Still;
    }

    fn wait(&mut self, now: Instant) {
        self.next = now + self.every * self.times;
    }

    /// It was looked through, and this is where it is.
    fn take(&mut self, found: Vec<Found>, now: Instant) {
        self.times = if found.is_empty() {
            (self.times * SLOWER).min(SLOWEST)
        } else {
            1
        };
        self.found = found;
        self.step = Step::Still;
        self.wait(now);
    }
}

/// What the thread is asked.
enum Ask {
    Find {
        number: u64,
        sought: Arc<Sought>,
        pixels: Vec<u8>,
        size: (usize, usize),
    },
    /// Wake the loop then.
    Wake(Instant),
}

enum Answer {
    Found(u64, Vec<Found>),
    Awake,
}

/// Every look there is, and the thread that looks.
#[derive(Debug, Default)]
pub(crate) struct Looks {
    each: Vec<Look>,
    thread: Option<(mpsc::Sender<Ask>, mpsc::Receiver<Answer>)>,
    numbers: u64,
    /// Whether the loop is to be woken for one that is not due yet.
    waking: bool,
}

impl Looks {
    /// Have `shower` look through `pixels` of `window`, as a pass does once
    /// it has copied them.
    #[cfg(test)]
    pub(crate) fn hand_in(
        &mut self,
        shower: Shower,
        window: u64,
        item: &crate::qml::region::Sought,
        (pixels, size, scale): (Vec<u8>, (usize, usize), f64),
    ) {
        let mut look = Look::new(shower);
        look.begin(window, item);
        look.step = Step::Sent(1, scale);
        let sought = look.sought.clone().expect("it varies");
        self.each.push(look);
        self.ask(Ask::Find {
            number: 1,
            sought,
            pixels,
            size,
        });
    }

    fn ask(&mut self, ask: Ask) {
        if self.thread.is_none() {
            let (asks, asked) = mpsc::channel();
            let (answers, answered) = mpsc::channel();
            let spawned = std::thread::Builder::new()
                .name("solium-find".to_owned())
                .spawn(move || look_for(&asked, &answers));
            if let Err(err) = spawned {
                tracing::warn!(?err, "no thread to look for pictures on");
                return;
            }
            self.thread = Some((asks, answered));
        }
        if let Some((asks, _)) = &self.thread {
            let _ = asks.send(ask);
        }
    }
}

/// The thread: one picture at a time, and the loop woken when it asked to be.
fn look_for(asked: &mpsc::Receiver<Ask>, answers: &mpsc::Sender<Answer>) {
    let mut wake: Option<Instant> = None;
    loop {
        let ask = match wake {
            None => asked
                .recv()
                .map_err(|_| mpsc::RecvTimeoutError::Disconnected),
            Some(at) => asked.recv_timeout(at.saturating_duration_since(Instant::now())),
        };
        let told = match ask {
            Ok(Ask::Wake(at)) => {
                wake = Some(at);
                continue;
            }
            Ok(Ask::Find {
                number,
                sought,
                pixels,
                size: (width, height),
            }) => Answer::Found(number, find(&sought, &pixels, width, height)),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                wake = None;
                Answer::Awake
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        };
        if answers.send_and_ring(told).is_err() {
            return;
        }
    }
}

fn sides(size: Size<i32, Physical>) -> (usize, usize) {
    let side = |each: i32| usize::try_from(each).unwrap_or(0);
    (side(size.w), side(size.h))
}

impl Solium {
    /// Once a loop: what the thread found, told to the items that asked.
    pub(crate) fn settle_looks(&mut self) {
        let Some((_, answers)) = &self.looks.thread else {
            return;
        };
        let answers: Vec<Answer> = answers.try_iter().collect();
        for answer in answers {
            match answer {
                Answer::Awake => {
                    self.looks.waking = false;
                    self.redraw = true;
                }
                Answer::Found(number, found) => {
                    let at = self.looks.each.iter_mut().find_map(|look| match look.step {
                        Step::Sent(sent, scale) if sent == number => Some((look, scale)),
                        _ => None,
                    });
                    if let Some((look, scale)) = at {
                        look.take(found, Instant::now());
                        let (shower, squares) = (look.shower.clone(), squares(&look.found, scale));
                        self.tell_found(&shower, &squares);
                    }
                }
            }
        }
    }

    fn tell_found(&mut self, (id, monitor, item): &Shower, squares: &[[f64; 3]]) {
        if let Some(surface) = self.surfaces.get_mut(*id) {
            surface.set_region_found(monitor, *item, squares);
        }
        self.redraw = true;
    }

    /// The looks as the items have them now, and the copies made in the last
    /// pass read: what was found is still there, or the thread is asked.
    pub(crate) fn look(&mut self, renderer: &mut GlesRenderer) {
        self.keep_looks();
        for index in 0..self.looks.each.len() {
            let Some(look) = self.looks.each.get_mut(index) else {
                continue;
            };
            if !matches!(look.step, Step::Copied(..)) {
                continue;
            }
            let Step::Copied(copy, size, scale) = std::mem::replace(&mut look.step, Step::Still)
            else {
                continue;
            };
            let now = Instant::now();
            look.wait(now);
            let Some(sought) = look.sought.clone() else {
                continue;
            };
            let pixels = match renderer.map_texture(&copy) {
                Ok(pixels) => pixels,
                Err(err) => {
                    tracing::debug!(?err, "a window's picture could not be read");
                    continue;
                }
            };
            let (width, height) = sides(size);
            if !look.found.is_empty()
                && look
                    .found
                    .iter()
                    .all(|each| still(&sought, pixels, (width, height), each))
            {
                // Found at once: nothing to tell.
                continue;
            }
            let pixels = pixels.to_vec();
            self.looks.numbers += 1;
            let number = self.looks.numbers;
            if let Some(look) = self.looks.each.get_mut(index) {
                look.step = Step::Sent(number, scale);
            }
            self.looks.ask(Ask::Find {
                number,
                sought,
                pixels,
                size: (width, height),
            });
        }
    }

    /// A look for each item that looks for something, and none for another.
    fn keep_looks(&mut self) {
        if self.looks.each.is_empty()
            && !self
                .regions
                .all()
                .any(|(_, held)| held.region.sought.is_some())
        {
            return;
        }
        let mut each = std::mem::take(&mut self.looks.each);
        let mut kept = Vec::with_capacity(each.len());
        for ((id, monitor), held) in self.regions.all() {
            let (Some(sought), Some(Subject::Window(window))) =
                (&held.region.sought, &held.region.picture)
            else {
                continue;
            };
            let shower = (*id, monitor.clone(), held.region.id);
            let mut look = each
                .iter()
                .position(|look| look.shower == shower)
                .map_or_else(|| Look::new(shower), |at| each.swap_remove(at));
            look.begin(*window, sought);
            kept.push(look);
        }
        self.looks.each = kept;
    }

    /// The items whose window is to be looked through in this pass. One that
    /// is not due yet has the loop woken for it, as the window may not draw
    /// again.
    pub(crate) fn due_to_look(&mut self) -> Vec<(Shower, Subject)> {
        if self.looks.each.is_empty() || self.lock.is_some() {
            return Vec::new();
        }
        let now = Instant::now();
        let mut due = Vec::new();
        let mut later: Option<Instant> = None;
        for look in &self.looks.each {
            let subject = Subject::Window(look.window);
            if look.sought.is_none()
                || !matches!(look.step, Step::Still)
                || self.pictured(&subject).is_none()
            {
                continue;
            }
            if look.next <= now {
                due.push((look.shower.clone(), subject));
            } else {
                later = Some(later.map_or(look.next, |at| at.min(look.next)));
            }
        }
        if let Some(at) = later.filter(|_| !self.looks.waking) {
            self.looks.waking = true;
            self.looks.ask(Ask::Wake(at));
        }
        due
    }

    /// Copy the windows `due` are to look through, now that they are drawn:
    /// those that have drawn something since they were last looked through.
    pub(crate) fn look_through(&mut self, renderer: &mut GlesRenderer, due: &[(Shower, Subject)]) {
        let now = Instant::now();
        for (shower, subject) in due {
            let Some(look) = self
                .looks
                .each
                .iter_mut()
                .find(|look| look.shower == *shower)
            else {
                continue;
            };
            look.wait(now);
            let Some(capture) = self.thumbnails.picture(subject) else {
                continue;
            };
            let (Some(target), Some(size), Some(inputs)) =
                (capture.target(), capture.drawn_size(), capture.drawn_from())
            else {
                continue;
            };
            if look.seen.as_ref() == Some(inputs) {
                continue;
            }
            let (inputs, mut texture) = (inputs.clone(), target.texture().clone());
            let all = Size::from((
                size.w.min(texture.width() as i32),
                size.h.min(texture.height() as i32),
            ));
            let copied = renderer.bind(&mut texture).and_then(|bound| {
                renderer.copy_framebuffer(&bound, Rectangle::from_size(all), Fourcc::Abgr8888)
            });
            crate::warp::release_framebuffer(renderer);
            match copied {
                Ok(copy) => {
                    look.step = Step::Copied(copy, size, inputs.scale());
                    look.seen = Some(inputs);
                    // Read in the next pass, whatever else there is to draw.
                    self.redraw = true;
                }
                Err(err) => tracing::debug!(?err, "a window's picture could not be copied"),
            }
        }
    }
}

/// How near a whole logical pixel an edge is taken to be on it: that is where
/// applications put what they draw, and a look is a fraction of one off.
const ON: f64 = 0.35;

/// Where each is, in the window's logical pixels: x, y and side.
fn squares(found: &[Found], scale: f64) -> Vec<[f64; 3]> {
    let on = |edge: f64| {
        let whole = edge.round();
        if (edge - whole).abs() <= ON {
            whole
        } else {
            edge
        }
    };
    found
        .iter()
        .map(|each| [each.x, each.y, each.side].map(|one| on(one / scale)))
        .collect()
}
