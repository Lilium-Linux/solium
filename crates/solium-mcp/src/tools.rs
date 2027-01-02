//! What an agent may do: the actions of a computer-use tool, by the names and
//! with the arguments models are taught, and the windows beside them.
//!
//! Every place is in pixels of the last screenshot, whatever it was scaled by,
//! and a zoom changes nothing of that.

use std::collections::BTreeMap;
use std::time::Duration;

use solium_json::Json;

use crate::desktop::Desktop;
use crate::picture::{Region, base64, fitted};

const LEFT: u32 = 0x110;
const RIGHT: u32 = 0x111;
const MIDDLE: u32 = 0x112;

/// The longest a key is held and a pause is waited, in seconds.
const LONGEST: f64 = 60.0;
/// The most notches one scroll turns.
const NOTCHES: u64 = 100;

/// How the server was started.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Settings {
    /// The seat to move, by name.
    pub(crate) seat: Option<String>,
    /// The longest side of a screenshot, in pixels.
    pub(crate) edge: u32,
    /// How long after an action a screenshot is taken at the soonest.
    pub(crate) settle: Duration,
    /// How long a typed key waits for the next.
    pub(crate) pause: Duration,
    /// The actions left out.
    pub(crate) without: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            seat: None,
            edge: 1568,
            settle: Duration::from_millis(250),
            pause: Duration::from_millis(4),
            without: Vec::new(),
        }
    }
}

/// What an argument is.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Kind {
    Place,
    Region,
    Text,
    Number,
    Way,
}

/// An action: its name, what it does, and its arguments, each with whether it
/// must be there.
pub(crate) type Tool = (
    &'static str,
    &'static str,
    &'static [(&'static str, Kind, bool, &'static str)],
);

const MODIFIERS: (&str, Kind, bool, &str) = (
    "text",
    Kind::Text,
    false,
    "Modifiers to hold meanwhile, such as `ctrl` or `ctrl+shift`",
);
const WHERE: (&str, Kind, bool, &str) = (
    "coordinate",
    Kind::Place,
    false,
    "[x, y] in pixels of the last screenshot; left out, where the pointer is",
);
const THERE: (&str, Kind, bool, &str) = (
    "coordinate",
    Kind::Place,
    true,
    "[x, y] in pixels of the last screenshot",
);

/// Every action there is.
pub(crate) const TOOLS: &[Tool] = &[
    (
        "screenshot",
        "Look at a monitor. Every coordinate after it is in pixels of this picture.",
        &[(
            "monitor",
            Kind::Text,
            false,
            "The monitor's name; left out, the one looked at last, or the first",
        )],
    ),
    (
        "zoom",
        "Look closely at a part of the last screenshot, at the screen's own resolution. Coordinates stay those of the screenshot.",
        &[(
            "region",
            Kind::Region,
            true,
            "[x0, y0, x1, y1] in pixels of the last screenshot",
        )],
    ),
    ("mouse_move", "Move the pointer.", &[THERE]),
    ("left_click", "Click the left button.", &[WHERE, MODIFIERS]),
    (
        "right_click",
        "Click the right button.",
        &[WHERE, MODIFIERS],
    ),
    (
        "middle_click",
        "Click the middle button.",
        &[WHERE, MODIFIERS],
    ),
    (
        "double_click",
        "Click the left button twice.",
        &[WHERE, MODIFIERS],
    ),
    (
        "triple_click",
        "Click the left button three times.",
        &[WHERE, MODIFIERS],
    ),
    (
        "left_click_drag",
        "Press the left button at one place, move to another and let go.",
        &[
            (
                "start_coordinate",
                Kind::Place,
                true,
                "[x, y] where the button goes down",
            ),
            THERE,
            MODIFIERS,
        ],
    ),
    (
        "left_mouse_down",
        "Press the left button and hold it, where the pointer is.",
        &[],
    ),
    ("left_mouse_up", "Let go of the left button.", &[]),
    (
        "cursor_position",
        "Where the pointer was last put, in pixels of the last screenshot.",
        &[],
    ),
    (
        "scroll",
        "Turn the wheel.",
        &[
            WHERE,
            ("scroll_direction", Kind::Way, true, "Which way"),
            ("scroll_amount", Kind::Number, true, "How many notches"),
            MODIFIERS,
        ],
    ),
    (
        "type",
        "Type a text, as it is, whatever the keyboard layout.",
        &[("text", Kind::Text, true, "What to type")],
    ),
    (
        "key",
        "Press a key or a combination, such as `Return`, `ctrl+s` or `alt+Tab`.",
        &[("text", Kind::Text, true, "The key or combination")],
    ),
    (
        "hold_key",
        "Hold a key or a combination down for a while.",
        &[
            ("text", Kind::Text, true, "The key or combination"),
            ("duration", Kind::Number, true, "Seconds"),
        ],
    ),
    (
        "wait",
        "Do nothing for a while.",
        &[("duration", Kind::Number, true, "Seconds")],
    ),
    (
        "windows",
        "The open windows: each one's id, title, application, and whether it has somebody's keyboard.",
        &[],
    ),
    (
        "focus_window",
        "Bring a window to the front and type into it from now on.",
        &[("id", Kind::Number, true, "The window's id, from `windows`")],
    ),
    (
        "launch",
        "Start a program with a shell command. Its window is yours to type into.",
        &[("command", Kind::Text, true, "The command")],
    ),
];

fn object<const N: usize>(fields: [(&str, Json); N]) -> Json {
    Json::Object(
        fields
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}

fn text(text: impl Into<String>) -> Json {
    Json::Text(text.into())
}

fn schema(kind: Kind, about: &str) -> Json {
    let numbers = |count: f64| {
        object([
            ("type", text("array")),
            ("items", object([("type", text("number"))])),
            ("minItems", Json::Number(count)),
            ("maxItems", Json::Number(count)),
            ("description", text(about)),
        ])
    };
    match kind {
        Kind::Place => numbers(2.0),
        Kind::Region => numbers(4.0),
        Kind::Text => object([("type", text("string")), ("description", text(about))]),
        Kind::Number => object([("type", text("number")), ("description", text(about))]),
        Kind::Way => object([
            ("type", text("string")),
            (
                "enum",
                Json::List(["up", "down", "left", "right"].map(text).to_vec()),
            ),
            ("description", text(about)),
        ]),
    }
}

/// The actions offered, as the protocol lists them.
pub(crate) fn listed(settings: &Settings) -> Json {
    let tools = TOOLS
        .iter()
        .filter(|(name, ..)| !settings.without.iter().any(|each| each == name))
        .map(|(name, about, arguments)| {
            let properties = arguments
                .iter()
                .map(|(key, kind, _, about)| ((*key).to_owned(), schema(*kind, about)))
                .collect::<BTreeMap<_, _>>();
            let required = arguments
                .iter()
                .filter(|(_, _, required, _)| *required)
                .map(|(key, ..)| text(*key))
                .collect();
            object([
                ("name", text(*name)),
                ("description", text(*about)),
                (
                    "inputSchema",
                    object([
                        ("type", text("object")),
                        ("properties", Json::Object(properties)),
                        ("required", Json::List(required)),
                    ]),
                ),
            ])
        })
        .collect();
    object([("tools", Json::List(tools))])
}

/// What was last looked at: the monitor, its own size and the picture's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Looked {
    monitor: usize,
    screen: (u32, u32),
    picture: (u32, u32),
}

/// The server's half that acts. It connects at the first action, so it can be
/// asked what it does outside a session.
#[derive(Debug)]
pub(crate) struct Hands {
    settings: Settings,
    desktop: Option<Desktop>,
    looked: Option<Looked>,
    pointer: Option<(u32, u32)>,
}

fn number(arguments: &Json, key: &str) -> Result<f64, String> {
    match arguments.get(key) {
        Some(Json::Number(number)) if number.is_finite() => Ok(*number),
        _ => Err(format!("`{key}` is a number")),
    }
}

fn seconds(arguments: &Json) -> Result<Duration, String> {
    let duration = number(arguments, "duration")?;
    if (0.0..=LONGEST).contains(&duration) {
        Ok(Duration::from_secs_f64(duration))
    } else {
        Err(format!("`duration` is from 0 to {LONGEST} seconds"))
    }
}

fn string<'a>(arguments: &'a Json, key: &str) -> Result<&'a str, String> {
    arguments
        .get(key)
        .and_then(Json::as_str)
        .ok_or_else(|| format!("`{key}` is a text"))
}

/// `count` whole pixels under `key`, none of them outside a picture `of` wide
/// and high. `tests::a_place_outside_the_screenshot_is_refused`.
fn pixels(
    arguments: &Json,
    key: &str,
    count: usize,
    of: (u32, u32),
) -> Result<Option<Vec<u32>>, String> {
    let list = match arguments.get(key) {
        None | Some(Json::Null) => return Ok(None),
        Some(Json::List(list)) if list.len() == count => list,
        Some(_) => return Err(format!("`{key}` is {count} numbers")),
    };
    list.iter()
        .enumerate()
        .map(|(index, value)| {
            let most = if index % 2 == 0 { of.0 } else { of.1 };
            match value {
                Json::Number(at) if (0.0..=f64::from(most)).contains(at) => {
                    #[expect(
                        clippy::cast_possible_truncation,
                        clippy::cast_sign_loss,
                        reason = "inside the picture, whose sides are u32"
                    )]
                    let at = at.round() as u32;
                    Ok(at)
                }
                _ => Err(format!(
                    "`{key}` is outside the last screenshot, which is {} by {}",
                    of.0, of.1
                )),
            }
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

fn place(arguments: &Json, key: &str, of: (u32, u32)) -> Result<Option<(u32, u32)>, String> {
    Ok(match pixels(arguments, key, 2, of)?.as_deref() {
        Some(&[x, y]) => Some((x, y)),
        _ => None,
    })
}

impl Hands {
    pub(crate) fn new(settings: Settings) -> Self {
        Self {
            settings,
            desktop: None,
            looked: None,
            pointer: None,
        }
    }

    fn desktop(&mut self) -> Result<&mut Desktop, String> {
        if self.desktop.is_none() {
            self.desktop = Some(Desktop::connect(self.settings.seat.as_deref())?);
        }
        self.desktop
            .as_mut()
            .ok_or_else(|| "no Wayland session".to_owned())
    }

    /// Does what was asked, and says so as the content of a result.
    pub(crate) fn run(&mut self, name: &str, arguments: &Json) -> Result<Json, String> {
        if !TOOLS.iter().any(|(each, ..)| *each == name)
            || self.settings.without.iter().any(|each| each == name)
        {
            return Err(format!("there is no action `{name}`"));
        }
        let done = self.act(name, arguments);
        // A session that went is looked for again at the next action.
        if done
            .as_ref()
            .is_err_and(|why| why.starts_with("the session went away"))
        {
            self.desktop = None;
        }
        done
    }

    fn act(&mut self, name: &str, arguments: &Json) -> Result<Json, String> {
        match name {
            "screenshot" => return self.screenshot(arguments),
            "zoom" => return self.zoom(arguments),
            "windows" => return self.windows(),
            "cursor_position" => {
                return Ok(said(match self.pointer {
                    Some((x, y)) => format!("[{x}, {y}]"),
                    None => "the pointer has not been moved yet".to_owned(),
                }));
            }
            "mouse_move" => self.at(arguments, true)?,
            "left_click" => self.click(arguments, LEFT, 1)?,
            "right_click" => self.click(arguments, RIGHT, 1)?,
            "middle_click" => self.click(arguments, MIDDLE, 1)?,
            "double_click" => self.click(arguments, LEFT, 2)?,
            "triple_click" => self.click(arguments, LEFT, 3)?,
            "left_mouse_down" => self.desktop()?.button(LEFT, true)?,
            "left_mouse_up" => self.desktop()?.button(LEFT, false)?,
            "left_click_drag" => self.drag(arguments)?,
            "scroll" => self.scroll(arguments)?,
            "type" => {
                let pause = self.settings.pause;
                self.desktop()?.types(string(arguments, "text")?, pause)?;
            }
            "key" => {
                let combo = string(arguments, "text")?;
                self.desktop()?.holding(combo, Duration::ZERO, |_| Ok(()))?;
            }
            "hold_key" => {
                let held = seconds(arguments)?;
                let combo = string(arguments, "text")?;
                self.desktop()?.holding(combo, held, |_| Ok(()))?;
            }
            "wait" => std::thread::sleep(seconds(arguments)?),
            "focus_window" => {
                let id = arguments
                    .get("id")
                    .and_then(Json::as_u64)
                    .ok_or("`id` is a window's id, from `windows`")?;
                self.desktop()?.focus(id)?;
            }
            "launch" => {
                // Connected first: its window is this seat's because this
                // program, which has the seat, is whose child it is.
                self.desktop()?;
                launch(string(arguments, "command")?)?;
            }
            _ => return Err(format!("there is no action `{name}`")),
        }
        Ok(said("OK"))
    }

    fn looked(&self) -> Result<Looked, String> {
        self.looked
            .ok_or_else(|| "take a screenshot first: coordinates are in its pixels".to_owned())
    }

    /// The pointer to where the arguments say, if they do.
    fn at(&mut self, arguments: &Json, must: bool) -> Result<(), String> {
        if arguments.get("coordinate").is_none() && !must {
            return Ok(());
        }
        let looked = self.looked()?;
        let to = place(arguments, "coordinate", looked.picture)?.ok_or("`coordinate` is [x, y]")?;
        self.desktop()?.point(looked.monitor, to, looked.picture)?;
        self.pointer = Some(to);
        Ok(())
    }

    /// `run` with the modifiers the arguments name held.
    fn held(
        &mut self,
        arguments: &Json,
        run: impl FnOnce(&mut Desktop) -> Result<(), String>,
    ) -> Result<(), String> {
        let modifiers = arguments
            .get("text")
            .and_then(Json::as_str)
            .filter(|text| !text.is_empty());
        let desktop = self.desktop()?;
        match modifiers {
            Some(combo) => desktop.holding(combo, Duration::ZERO, run),
            None => run(desktop),
        }
    }

    fn click(&mut self, arguments: &Json, button: u32, times: u32) -> Result<(), String> {
        self.at(arguments, false)?;
        self.held(arguments, |desktop| {
            for _ in 0..times {
                desktop.button(button, true)?;
                desktop.button(button, false)?;
            }
            Ok(())
        })
    }

    fn drag(&mut self, arguments: &Json) -> Result<(), String> {
        let looked = self.looked()?;
        let of = looked.picture;
        let from =
            place(arguments, "start_coordinate", of)?.ok_or("`start_coordinate` is [x, y]")?;
        let to = place(arguments, "coordinate", of)?.ok_or("`coordinate` is [x, y]")?;
        self.held(arguments, |desktop| {
            desktop.drag(looked.monitor, from, to, of, LEFT)
        })?;
        self.pointer = Some(to);
        Ok(())
    }

    fn scroll(&mut self, arguments: &Json) -> Result<(), String> {
        let amount = arguments
            .get("scroll_amount")
            .and_then(Json::as_u64)
            .filter(|amount| *amount <= NOTCHES)
            .and_then(|amount| i32::try_from(amount).ok())
            .ok_or_else(|| format!("`scroll_amount` is a whole number up to {NOTCHES}"))?;
        let (right, down) = match string(arguments, "scroll_direction")? {
            "up" => (0, -amount),
            "down" => (0, amount),
            "left" => (-amount, 0),
            "right" => (amount, 0),
            _ => return Err("`scroll_direction` is up, down, left or right".to_owned()),
        };
        self.at(arguments, false)?;
        self.held(arguments, |desktop| desktop.scroll(right, down))
    }

    fn screenshot(&mut self, arguments: &Json) -> Result<Json, String> {
        let (edge, settle) = (self.settings.edge, self.settings.settle);
        let last = self.looked.map_or(0, |looked| looked.monitor);
        let desktop = self.desktop()?;
        let monitors: Vec<String> = desktop.monitors().into_iter().map(str::to_owned).collect();
        let monitor = match arguments.get("monitor").and_then(Json::as_str) {
            None => last,
            Some(wanted) => monitors
                .iter()
                .position(|name| name == wanted)
                .ok_or_else(|| {
                    format!("no monitor is called {wanted:?}; there are {monitors:?}")
                })?,
        };
        let screen = desktop.picture(monitor, settle)?;
        let (width, height) = fitted(screen.width, screen.height, edge);
        let whole = Region {
            x: 0,
            y: 0,
            width: screen.width,
            height: screen.height,
        };
        let png = screen.scaled(whole, width, height).png()?;
        let looked = Looked {
            monitor,
            screen: (screen.width, screen.height),
            picture: (width, height),
        };
        if self.looked.replace(looked) != Some(looked) {
            self.pointer = None;
        }
        let about = format!(
            "{width} by {height}, monitor {} of {monitors:?}",
            monitors.get(monitor).map_or("", String::as_str)
        );
        Ok(Json::List(vec![image(&png), line(about)]))
    }

    fn zoom(&mut self, arguments: &Json) -> Result<Json, String> {
        let (edge, settle) = (self.settings.edge, self.settings.settle);
        let looked = self.looked()?;
        let corners = pixels(arguments, "region", 4, looked.picture)?;
        let Some(&[x0, y0, x1, y1]) = corners.as_deref() else {
            return Err("`region` is [x0, y0, x1, y1]".to_owned());
        };
        if x1 <= x0 || y1 <= y0 {
            return Err("`region` ends right of and below where it starts".to_owned());
        }
        let screen = self.desktop()?.picture(looked.monitor, settle)?;
        let region = on_screen(
            [x0, y0, x1, y1],
            looked.picture,
            (screen.width, screen.height),
        );
        let (width, height) = fitted(region.width, region.height, edge);
        let png = screen.scaled(region, width, height).png()?;
        Ok(Json::List(vec![image(&png)]))
    }

    fn windows(&mut self) -> Result<Json, String> {
        let windows = self
            .desktop()?
            .windows()
            .ok_or("the compositor does not list its windows to programs")?;
        let rows = windows
            .into_iter()
            .map(|window| {
                #[expect(clippy::cast_precision_loss, reason = "a count, far below 2^53")]
                let id = Json::Number(window.id as f64);
                object([
                    ("id", id),
                    ("title", text(window.title)),
                    ("app", text(window.app)),
                    ("focused", Json::Bool(window.focused)),
                    ("minimized", Json::Bool(window.minimized)),
                ])
            })
            .collect();
        Ok(said(Json::List(rows).render()))
    }
}

/// A part of the picture sent, as the part of the screen it shows.
/// `tests::a_zoom_is_of_the_screens_own_pixels`.
fn on_screen([x0, y0, x1, y1]: [u32; 4], picture: (u32, u32), screen: (u32, u32)) -> Region {
    let of = |at: u32, picture: u32, screen: u32| {
        u32::try_from(u64::from(at) * u64::from(screen) / u64::from(picture.max(1)))
            .unwrap_or(screen)
    };
    let (x, y) = (of(x0, picture.0, screen.0), of(y0, picture.1, screen.1));
    Region {
        x,
        y,
        width: (of(x1, picture.0, screen.0) - x).max(1),
        height: (of(y1, picture.1, screen.1) - y).max(1),
    }
}

/// Starts a program and stays its parent, which is how its window is known to
/// be this seat's. Nothing of it reaches the protocol's own output.
fn launch(command: &str) -> Result<(), String> {
    use std::process::{Command, Stdio};
    let mut child = Command::new("sh")
        .args(["-c", command])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| format!("it did not start: {err}"))?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

fn line(said: impl Into<String>) -> Json {
    object([("type", text("text")), ("text", text(said))])
}

fn said(said: impl Into<String>) -> Json {
    Json::List(vec![line(said)])
}

fn image(png: &[u8]) -> Json {
    object([
        ("type", text("image")),
        ("data", text(base64(png))),
        ("mimeType", text("image/png")),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(json: &str) -> Json {
        Json::parse(json).expect("json")
    }

    #[test]
    fn a_place_outside_the_screenshot_is_refused() {
        let of = (1280, 720);
        let at = |json: &str| place(&read(json), "coordinate", of);
        assert_eq!(at(r#"{"coordinate":[10.4,719]}"#), Ok(Some((10, 719))));
        assert_eq!(at("{}"), Ok(None));
        for wrong in ["[1281,5]", "[-1,5]", "[1]", "\"10,5\"", "[1,\"a\"]"] {
            let json = format!(r#"{{"coordinate":{wrong}}}"#);
            assert!(at(&json).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_zoom_is_of_the_screens_own_pixels() {
        assert_eq!(
            on_screen([640, 0, 1280, 360], (1280, 720), (2560, 1440)),
            Region {
                x: 1280,
                y: 0,
                width: 1280,
                height: 720
            }
        );
    }

    #[test]
    fn an_action_left_out_is_neither_listed_nor_done() {
        let settings = Settings {
            without: vec!["launch".to_owned()],
            ..Settings::default()
        };
        let list = listed(&settings).render();
        assert!(list.contains("left_click_drag") && !list.contains("launch"));
        let mut hands = Hands::new(settings);
        let why = hands.run("launch", &read(r#"{"command":"true"}"#));
        assert_eq!(why, Err("there is no action `launch`".to_owned()));
    }

    #[test]
    fn a_click_before_a_screenshot_says_what_is_missing() {
        let mut hands = Hands::new(Settings::default());
        let why = hands.run("left_click", &read(r#"{"coordinate":[1,1]}"#));
        assert!(why.is_err_and(|why| why.contains("screenshot first")));
    }
}
