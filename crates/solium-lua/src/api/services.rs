//! The session services: notifications, the tray, media and audio.

use mlua::{Lua, Table, Value};

use crate::*;

/// The machine's own services, each with an event of its name.
pub(crate) const MACHINE: [&str; 7] = [
    "network",
    "bluetooth",
    "power",
    "brightness",
    "session",
    "night_light",
    "sensors",
];

/// The services this configuration has asked the compositor to follow.
#[derive(Debug, Default)]
struct Followed(std::collections::BTreeSet<&'static str>);

/// Have the compositor follow one of [`MACHINE`], once.
pub(crate) fn follow(lua: &Lua, name: &str) -> mlua::Result<()> {
    let Some(name) = MACHINE.into_iter().find(|each| *each == name) else {
        return Ok(());
    };
    if lua.app_data_ref::<Followed>().is_none() {
        lua.set_app_data(Followed::default());
    }
    let fresh = lua
        .app_data_mut::<Followed>()
        .is_some_and(|mut followed| followed.0.insert(name));
    if fresh {
        let name = solium_wm_protocol::DocNode::Text(name.to_owned());
        super::settings::configure(lua, "follow", vec![name])?;
    }
    Ok(())
}

/// What one of [`MACHINE`] is now.
pub(crate) fn machine_service(lua: &Lua, name: &str) -> mlua::Result<Value> {
    follow(lua, name)?;
    match mirror(lua).services.get(name) {
        Some(view) => convert::doc_to_lua(view, lua),
        None => {
            let none = lua.create_table()?;
            none.set("available", false)?;
            Ok(Value::Table(none))
        }
    }
}

/// Add this area's functions to `sol`.
pub(crate) fn register(lua: &Lua, sol: &Table) -> mlua::Result<()> {
    // Notifications (03 §3.2.11, #346). `sol.notifications{ serve = true,
    // timeouts = { low = 5000, normal = 7000, critical = 0 }, history = { max
    // = 200 } }` sets them, each key left out keeping its default and one of
    // the wrong kind named in the log; a timeout of 0 is never. With no
    // table, `sol.notifications()` answers what they are: `available`,
    // `serving`, `dnd`, `owner`, `banners` and `history`, newest first.
    // `tests::sol_notifications_sets_the_service_and_answers_its_rows`.
    sol.set(
        "notifications",
        lua.create_function(|lua, options: Option<mlua::Table>| -> mlua::Result<Value> {
            let Some(options) = options else {
                return match mirror(lua).services.get("notifications") {
                    Some(view) => convert::doc_to_lua(view, lua),
                    None => Ok(Value::Nil),
                };
            };
            super::settings::configure(
                lua,
                "notifications",
                convert::wire_section(Some(options))?,
            )?;
            Ok(Value::Nil)
        })?,
    )?;

    // The tray (#363). `sol.tray{ serve = true }` makes Solium the session's
    // `org.kde.StatusNotifierWatcher`, so applications' tray icons come to
    // it; with no table, `sol.tray()` answers what it holds: `available`,
    // `serving`, `owner` and `items`, in the order they first answered. Its
    // actions go through `sol.act`: `tray.activate { id, x, y }` and the
    // rest.
    // `tests::sol_tray_sets_the_service_and_answers_its_items`.
    sol.set(
        "tray",
        lua.create_function(|lua, options: Option<mlua::Table>| -> mlua::Result<Value> {
            let Some(options) = options else {
                return match mirror(lua).services.get("tray") {
                    Some(view) => convert::doc_to_lua(view, lua),
                    None => Ok(Value::Nil),
                };
            };
            super::settings::configure(lua, "tray", convert::wire_section(Some(options))?)?;
            Ok(Value::Nil)
        })?,
    )?;

    // Media (#379). `sol.media{ watch = true }` follows the session's MPRIS
    // players; with no table, `sol.media()` answers what it holds:
    // `available`, `players` in the order they appeared, and `active`, each
    // with its `position` where it is now. Its actions go through `sol.act`:
    // `media.play_pause` and the rest, on the active player with no `id`.
    // `tests::sol_media_sets_the_service_and_answers_its_players`.
    sol.set(
        "media",
        lua.create_function(|lua, options: Option<mlua::Table>| -> mlua::Result<Value> {
            let Some(options) = options else {
                return match mirror(lua).services.get("media") {
                    Some(view) => convert::doc_to_lua(view, lua),
                    None => Ok(Value::Nil),
                };
            };
            super::settings::configure(lua, "media", convert::wire_section(Some(options))?)?;
            Ok(Value::Nil)
        })?,
    )?;

    // Audio (03 §3.2.5, #347). `sol.audio{ max = 1.0, step = 0.05 }` sets its
    // limits; `sol.audio()` answers what it is: `available`, `ready`,
    // `output`, `input`, `outputs` and `inputs`, every application's playback
    // stream as `streams`, and each window's streams as one, by the window's
    // id, as `windows` (#416). Either starts it. Volume and mute go through
    // `sol.act`: `audio.volume { target | window, value | by }`,
    // `audio.mute { target | window, value }`, `audio.default { endpoint }`.
    // `tests::sol_audio_sets_its_limits_and_answers_its_endpoints`.
    sol.set(
        "audio",
        lua.create_function(|lua, options: Option<mlua::Table>| -> mlua::Result<Value> {
            let Some(options) = options else {
                super::settings::configure(lua, "audio", vec![solium_wm_protocol::DocNode::Nil])?;
                return match mirror(lua).services.get("audio") {
                    Some(view) => convert::doc_to_lua(view, lua),
                    None => Ok(Value::Nil),
                };
            };
            super::settings::configure(lua, "audio", convert::wire_section(Some(options))?)?;
            Ok(Value::Nil)
        })?,
    )?;

    // The machine's own (#167): `sol.network()`, `sol.bluetooth()`,
    // `sol.power()` and `sol.brightness()` answer what each is, and
    // `sol.session()` too beside its settings (`settings.rs`). The first
    // call is what has Solium follow the service, as is listening to its
    // event, so the first answer of all is `{ available = false }` and the
    // event says when it is known. Their actions go through `sol.act`.
    // `tests::a_service_is_followed_once_it_is_asked_for`.
    for name in ["network", "bluetooth", "power", "brightness"] {
        sol.set(
            name,
            lua.create_function(move |lua, ()| machine_service(lua, name))?,
        )?;
    }

    // The night light (#69). `sol.night_light{ enabled = true, temperature =
    // 4000, from = "21:30", to = "06:30" }` sets it; with no table,
    // `sol.night_light()` answers it as it is now. By hand it goes through
    // `sol.act`: `night_light.set { on, temperature }`.
    // `tests::sol_night_light_reads_its_hours_and_names_a_wrong_one`.
    sol.set(
        "night_light",
        lua.create_function(|lua, options: Option<mlua::Table>| -> mlua::Result<Value> {
            let Some(options) = options else {
                return machine_service(lua, "night_light");
            };
            super::settings::configure(lua, "night_light", convert::wire_section(Some(options))?)?;
            Ok(Value::Nil)
        })?,
    )?;

    // The sensors. `sol.sensors{ motion_hz = 60 }` sets how often the lean is
    // read; with no table, `sol.sensors()` answers what they say now.
    // `tests::sol_sensors_reads_its_rate_and_keeps_the_default_of_a_wrong_one`.
    sol.set(
        "sensors",
        lua.create_function(|lua, options: Option<mlua::Table>| -> mlua::Result<Value> {
            let Some(options) = options else {
                return machine_service(lua, "sensors");
            };
            super::settings::configure(lua, "sensors", convert::wire_section(Some(options))?)?;
            Ok(Value::Nil)
        })?,
    )?;

    // `sol.notify{ summary, body, icon, urgency, timeout, actions = { { key,
    // label, fn } } }`: one of the shell's own notifications, with no bus
    // behind it, through the same decision and model as any other (03
    // §3.2.11). An action's `fn` runs when it is invoked; `key = "default"`
    // is a click on the body.
    // `tests::sol_notify_queues_one_of_the_shells_own_with_its_actions`.
    static NOTIFY_TOKENS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    sol.set(
        "notify",
        lua.create_function(|lua, options: mlua::Table| {
            let text = |key: &str| -> String {
                match options.get::<Value>(key) {
                    Ok(Value::String(text)) => text.to_string_lossy(),
                    _ => String::new(),
                }
            };
            let summary = text("summary");
            if summary.is_empty() {
                return Err(mlua::Error::runtime("sol.notify needs a summary"));
            }
            // Anything but the two other words is normal, as it always was.
            let urgency = match text("urgency").as_str() {
                word @ ("low" | "critical") => word.to_owned(),
                _ => "normal".to_owned(),
            };
            let expire_timeout = match options.get::<Value>("timeout") {
                Ok(value) => number(&value)
                    .filter(|ms| *ms >= 0.0 && *ms <= f64::from(i32::MAX))
                    .map_or(-1, |ms| ms as i32),
                Err(_) => -1,
            };
            let mut actions = Vec::new();
            let functions = lua.create_table()?;
            if let Ok(Value::Table(list)) = options.get::<Value>("actions") {
                for entry in list.sequence_values::<mlua::Table>() {
                    let entry = entry?;
                    let key: String = entry.get::<Option<String>>("key")?.unwrap_or_default();
                    if key.is_empty() {
                        continue;
                    }
                    let label: String = entry.get::<Option<String>>("label")?.unwrap_or_default();
                    if let Ok(Value::Function(run)) = entry.get::<Value>("fn") {
                        functions.set(key.clone(), run)?;
                    }
                    actions.push((key, label));
                }
            }
            let token = if functions.is_empty() {
                0
            } else {
                let token = NOTIFY_TOKENS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                let sol: Table = lua.globals().get("sol")?;
                let kept: Table = sol.get("_notify_actions")?;
                kept.set(token, functions)?;
                token
            };
            let notify = solium_wm_protocol::Notify {
                token,
                summary,
                body: text("body"),
                icon: text("icon"),
                urgency,
                actions: actions
                    .into_iter()
                    .map(|(key, label)| solium_wm_protocol::NotifyAction { key, label })
                    .collect(),
                expire_timeout,
            };
            with_pending(lua, |pending| {
                pending.push(solium_wm_protocol::Command::Notify(notify));
            })
        })?,
    )?;

    Ok(())
}
