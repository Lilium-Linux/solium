//! `sol.ipc`: the names `solium msg` may call, and what each answers (#476).
//! The socket is the compositor's (`solium::calls`).

use mlua::{Lua, Table, Value};
use solium_wm_protocol as wire;

use crate::*;

/// Run the function of the name called, and answer with what it returned or
/// with why it did not. Only a name `sol.ipc` was given can be called.
/// `solium::state::tests::calls::a_program_is_handed_what_the_function_returned`.
pub(crate) fn answer(lua: &Lua, sol: &Table, call: wire::Call) -> mlua::Result<bool> {
    let calls: Table = sol.get("_calls")?;
    let (value, error) = match call.name {
        None => (Some(names(&calls)?), None),
        Some(name) => match calls.get::<Option<mlua::Function>>(name.as_str())? {
            None => (
                None,
                Some(format!(
                    "nothing is called {name}; solium msg --list says what is"
                )),
            ),
            Some(run) => match returned(lua, sol, &name, &run, call.arguments)? {
                Ok(value) => (value, None),
                Err(why) => (None, Some(why)),
            },
        },
    };
    with_pending(lua, |pending| {
        pending.push(wire::Command::AnswerCall(wire::CallAnswer {
            id: call.id,
            value,
            error,
        }));
    })?;
    Ok(true)
}

/// The names there are, sorted, as a JSON list.
fn names(calls: &Table) -> mlua::Result<String> {
    let mut names = calls
        .pairs::<String, Value>()
        .map(|pair| pair.map(|(name, _)| name))
        .collect::<mlua::Result<Vec<_>>>()?;
    names.sort_unstable();
    Ok(solium_json::Json::List(names.into_iter().map(solium_json::Json::Text).collect()).render())
}

/// What `run` returned, as JSON text, or why it did not, under the handler
/// deadline and struck as any other handler is.
fn returned(
    lua: &Lua,
    sol: &Table,
    name: &str,
    run: &mlua::Function,
    arguments: Vec<String>,
) -> mlua::Result<Result<Option<String>, String>> {
    let strikes: Table = sol.get("_strikes")?;
    if strikes.get::<Option<u32>>(run)?.unwrap_or(0) >= STRIKES {
        return Ok(Err(format!(
            "{name} was stopped three times, and is taken out until the configuration is reloaded"
        )));
    }
    start_clock(lua);
    let value = match run.call::<Value>(mlua::Variadic::from_iter(arguments)) {
        Ok(Value::Nil) => return Ok(Ok(None)),
        Ok(value) => solium_json::Json::from_lua(&value),
        Err(err) => {
            if err.to_string().contains(STOPPED) {
                strike(lua, &strikes, run, "ipc", &err)?;
            } else {
                tracing::error!(%err, name, "a sol.ipc function failed");
            }
            return Ok(Err(said(&err)));
        }
    };
    Ok(match value {
        Ok(Some(value)) => Ok(Some(value.render())),
        Ok(None) => Err(format!("{name} returned something JSON has no word for")),
        Err(err) => Err(said(&err)),
    })
}

/// An error as the program is told it: what was said, without the traceback,
/// which is in the log.
pub(crate) fn said(err: &mlua::Error) -> String {
    let text = err.to_string();
    let text = text.strip_prefix("runtime error: ").unwrap_or(&text);
    text.split("\nstack traceback:")
        .next()
        .unwrap_or_default()
        .to_owned()
}
