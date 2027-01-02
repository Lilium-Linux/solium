//! What the configuration tells the scenes and answers them: `sol.publish`,
//! a value every scene reads as `Solium.data.<name>`, and `sol.answer`, what
//! a scene's `Solium.request` is answered with (#474).

use mlua::{Lua, Table, Value};
use solium_json::Json;
use solium_wm_protocol as wire;

use crate::*;

/// `sol.publish`, `sol.answer`, `sol.list`, `sol.window` and `sol.morph`.
pub(crate) fn register(lua: &Lua, sol: &Table) -> mlua::Result<()> {
    // `sol.publish(name, value)`: `nil` takes the name away.
    // `solium::script::tests::scenes::a_published_value_goes_to_the_compositor_as_json`.
    sol.set(
        "publish",
        lua.create_function(|lua, (name, value): (String, Value)| {
            if !is_identifier(&name) {
                return Err(mlua::Error::runtime(format!(
                    "sol.publish: {name:?} cannot be a name: letters, digits and _, and no digit \
                     first"
                )));
            }
            let value = match value {
                Value::Nil => None,
                value => Some(
                    Json::from_lua_naming(&value, &name)
                        .map_err(|err| mlua::Error::runtime(format!("sol.publish: {err}")))?
                        .render(),
                ),
            };
            with_pending(lua, |pending| {
                pending.push(wire::Command::Publish(wire::Published { name, value }));
            })
        })?,
    )?;

    // `sol.answer(action, fn(data, reply, from))`: what a scene's
    // `Solium.request(action, ...)` is answered with. Nil takes it away.
    sol.set(
        "answer",
        lua.create_function(|lua, (action, run): (String, Option<mlua::Function>)| {
            lua.globals()
                .get::<Table>("sol")?
                .get::<Table>("_answers")?
                .set(action, run)
        })?,
    )?;

    // `sol.window(name, {...})`: a scene that is an ordinary window, opened,
    // or changed and given the keyboard when it is open already; `false`
    // closes it. What its scene sends is told to `sol.on("surface", …)`.
    // `solium::script::tests::scenes::a_scene_is_opened_as_a_window`.
    sol.set(
        "window",
        lua.create_function(|lua, (name, options): (String, Value)| {
            let Value::Table(options) = options else {
                return with_pending(lua, |pending| {
                    pending.push(wire::Command::SceneWindowGone(name));
                });
            };
            let side = |key: &str, least: u32| -> mlua::Result<u32> {
                Ok(options
                    .get::<Option<f64>>(key)?
                    .filter(|side| *side >= 1.0)
                    .map_or(least, |side| {
                        #[expect(
                            clippy::cast_possible_truncation,
                            clippy::cast_sign_loss,
                            reason = "a side in pixels, held to what one can be"
                        )]
                        let side = side.round().min(16384.0) as u32;
                        side
                    }))
            };
            let properties = match options.get::<Option<Table>>("properties")? {
                Some(table) => to_wire::object(&Json::object_from_lua(&table)?),
                None => to_wire::object(&std::collections::BTreeMap::new()),
            };
            let window = wire::SceneWindow {
                scene: options.get("scene")?,
                title: options
                    .get::<Option<String>>("title")?
                    .unwrap_or_else(|| name.clone()),
                app_id: options
                    .get::<Option<String>>("app_id")?
                    .unwrap_or_else(|| format!("solium.{name}")),
                width: side("w", 360)?,
                height: side("h", 480)?,
                properties,
                morph: options.get("morph")?,
                keep: options.get::<Option<bool>>("keep")?.unwrap_or(false),
                wait: !options.get::<Option<bool>>("open")?.unwrap_or(true),
                name,
            };
            with_pending(lua, |pending| {
                pending.push(wire::Command::SceneWindow(window));
            })
        })?,
    )?;

    // `sol.morph(id, name)`: a window is an end of the thing an item of a
    // scene names as its `Solium.morph.name`, or, with no name, of none. And
    // `sol.morph(config.morph)`, how such a window comes and goes.
    // `solium::script::tests::scenes::a_window_is_named_an_end_of_a_thing`.
    sol.set(
        "morph",
        lua.create_function(|lua, (what, name): (Value, Option<String>)| match what {
            Value::Integer(id) => {
                let id = u64::try_from(id)
                    .map_err(|_| mlua::Error::runtime("sol.morph: that is no window's id"))?;
                with_pending(lua, |pending| {
                    pending.push(wire::Command::WindowMorph(wire::WindowMorph { id, name }));
                })
            }
            Value::Table(options) => {
                crate::api::settings::configure(lua, "morph", convert::wire_section(Some(options))?)
            }
            Value::Nil => {
                crate::api::settings::configure(lua, "morph", convert::wire_section(None)?)
            }
            _ => Err(mlua::Error::runtime(
                "sol.morph takes a window's id and a name, or a table of settings",
            )),
        })?,
    )?;

    // `sol.list(table)`: a list even while it is empty, which a scene's
    // `Repeater` would otherwise take for an object.
    sol.set(
        "list",
        lua.create_function(|lua, table: Option<Table>| {
            let table = match table {
                Some(table) => table,
                None => lua.create_table()?,
            };
            let meta = match table.metatable() {
                Some(meta) => meta,
                None => lua.create_table()?,
            };
            meta.raw_set(solium_json::LISTED, true)?;
            table.set_metatable(Some(meta))?;
            Ok(table)
        })?,
    )?;
    Ok(())
}

/// A name a scene writes after `Solium.data.`.
fn is_identifier(name: &str) -> bool {
    let mut letters = name.chars();
    letters
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && letters.all(|each| each.is_ascii_alphanumeric() || each == '_')
}

/// Run what answers `ask`, and answer with what it returned, or with what
/// went wrong. One that returns nothing has until later to call the `reply`
/// it was handed; only the first answer counts.
/// `solium::script::tests::scenes::a_scenes_request_is_answered_now_or_later`.
pub(crate) fn answer(lua: &Lua, sol: &Table, ask: wire::SceneAsk) -> mlua::Result<bool> {
    let wire::SceneAsk {
        id,
        monitor,
        action,
        data,
    } = ask;
    let run = sol
        .get::<Table>("_answers")?
        .get::<Option<mlua::Function>>(action.as_str())?;
    let Some(run) = run else {
        say(
            lua,
            id,
            Err(format!("nothing in the configuration answers {action}")),
        )?;
        return Ok(true);
    };
    let strikes: Table = sol.get("_strikes")?;
    if strikes.get::<Option<u32>>(&run)?.unwrap_or(0) >= STRIKES {
        say(
            lua,
            id,
            Err(format!(
                "{action} was stopped three times, and is taken out until the configuration is \
                 reloaded"
            )),
        )?;
        return Ok(true);
    }
    let reply = lua.create_function(move |lua, (value, error): (Value, Option<String>)| {
        say(lua, id, error.map_or_else(|| read(&value), Err))
    })?;
    let from = lua.create_table()?;
    from.set("monitor", monitor)?;
    let data = Json::parse(&data)
        .and_then(|json| json.to_lua(lua).ok())
        .unwrap_or(Value::Nil);
    start_clock(lua);
    match run.call::<Value>((data, reply, from)) {
        Ok(Value::Nil) => {}
        Ok(value) => say(lua, id, read(&value))?,
        Err(err) => {
            if err.to_string().contains(STOPPED) {
                strike(lua, &strikes, &run, "answer", &err)?;
            } else {
                tracing::error!(%err, action, "a sol.answer function failed");
            }
            say(lua, id, Err(crate::ipc::said(&err)))?;
        }
    }
    Ok(true)
}

/// What a function returned, as JSON text, or why a scene cannot have it.
fn read(value: &Value) -> Result<Option<String>, String> {
    match value {
        Value::Nil => Ok(None),
        value => Json::from_lua_naming(value, "the answer")
            .map(|json| Some(json.render()))
            .map_err(|err| crate::ipc::said(&err)),
    }
}

fn say(lua: &Lua, id: u64, outcome: Result<Option<String>, String>) -> mlua::Result<()> {
    let (value, error) = match outcome {
        Ok(value) => (value, None),
        Err(error) => (None, Some(error)),
    };
    with_pending(lua, |pending| {
        pending.push(wire::Command::AnswerScene(wire::SceneAnswer {
            id,
            value,
            error,
        }));
    })
}
