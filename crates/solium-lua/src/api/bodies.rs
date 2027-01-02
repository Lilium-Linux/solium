//! Bodies and worlds (`sol.body`, `sol.world`, `sol.push`), which the
//! compositor moves for every frame it draws, and the frame clock
//! (`sol.frame_clock`). Each hands the protocol's own command over; what a
//! body is made of is the protocol's `body` record, by the same names with
//! `_` for `-`.
//!
//! A key nobody knows is an error at the line that wrote it: a `bounce` that
//! was meant to be `restitution` would otherwise be a body that does not
//! bounce, with nothing to say why.

use mlua::{Lua, Table, Value};
use solium_wm_protocol as wire;
use wire::Command;

use crate::*;

/// How stiff a spring is when its table does not say, and how damped: what
/// brings a body of mass 1 there without passing it.
const STIFFNESS: f64 = 170.0;
const DAMPING: f64 = 26.0;

pub(crate) fn register(lua: &Lua, sol: &Table) -> mlua::Result<()> {
    sol.set(
        "world",
        lua.create_function(|lua, (name, options): (String, Option<Table>)| {
            let world = world(name, options.as_ref())?;
            with_pending(lua, |pending| pending.push(Command::World(world)))
        })?,
    )?;
    sol.set(
        "world_gone",
        lua.create_function(|lua, name: String| {
            with_pending(lua, |pending| pending.push(Command::WorldGone(name)))
        })?,
    )?;
    sol.set(
        "body",
        lua.create_function(|lua, (of, options): (Value, Option<Table>)| {
            let body = body(of_from(&of, "sol.body")?, options.as_ref())?;
            with_pending(lua, |pending| pending.push(Command::Body(body)))
        })?,
    )?;
    // What was the body of it comes to a stop by the motion `sol.animate` set.
    sol.set(
        "body_gone",
        lua.create_function(|lua, of: Value| {
            let of = of_from(&of, "sol.body_gone")?;
            with_pending(lua, |pending| {
                let motion = to_wire::motion(pending.animation);
                pending.push(Command::BodyGone(wire::BodyGone { of, motion }));
            })
        })?,
    )?;
    sol.set(
        "body_state",
        lua.create_function(|lua, of: Value| {
            let of = of_from(&of, "sol.body_state")?;
            let Some(wire::Reply::Body(Some(state))) = ask(lua, wire::Query::Body(of)) else {
                return Ok(None);
            };
            let out = lua.create_table()?;
            out.set("x", state.x)?;
            out.set("y", state.y)?;
            out.set("angle", state.angle)?;
            out.set("speed_x", state.speed_x)?;
            out.set("speed_y", state.speed_y)?;
            out.set("spin", state.spin)?;
            out.set("resting", state.resting)?;
            out.set("held", state.held)?;
            Ok(Some(out))
        })?,
    )?;
    sol.set(
        "push",
        lua.create_function(|lua, (of, by): (Value, Table)| {
            let of = of_from(&of, "sol.push")?;
            only(&by, "sol.push", &["x", "y", "spin"])?;
            let push = wire::Push {
                of,
                x: number(&by, "x")?.unwrap_or(0.0),
                y: number(&by, "y")?.unwrap_or(0.0),
                spin: number(&by, "spin")?.unwrap_or(0.0),
            };
            with_pending(lua, |pending| pending.push(Command::Push(push)))
        })?,
    )?;
    sol.set(
        "frame_clock",
        lua.create_function(|lua, (on, monitor): (bool, Option<String>)| {
            with_pending(lua, |pending| {
                pending.push(Command::FrameClock(wire::FrameClock { monitor, on }));
            })
        })?,
    )?;
    Ok(())
}

/// What the compositor says a body did, or met, as the tables a `"bodies"`
/// listener is handed.
pub(crate) fn told(lua: &Lua, told: Vec<wire::BodyTold>) -> mlua::Result<Table> {
    let out = lua.create_table()?;
    for (index, wire::BodyTold { of, did }) in told.into_iter().enumerate() {
        let row = lua.create_table()?;
        row.set("of", named(lua, of)?)?;
        match did {
            wire::BodyDid::Hit(hit) => {
                row.set("did", "hit")?;
                match hit.with {
                    wire::BodyMet::Body(other) => row.set("body", named(lua, other)?)?,
                    wire::BodyMet::Wall(side) => row.set("wall", side)?,
                    wire::BodyMet::Block(block) => row.set("block", u64::from(block) + 1)?,
                }
                row.set("speed", hit.speed)?;
                row.set("x", hit.x)?;
                row.set("y", hit.y)?;
            }
            wire::BodyDid::Rest(rect) => {
                row.set("did", "rest")?;
                row.set("x", rect.x)?;
                row.set("y", rect.y)?;
                row.set("w", rect.w)?;
                row.set("h", rect.h)?;
            }
            wire::BodyDid::Left => row.set("did", "left")?,
            wire::BodyDid::Back => row.set("did", "back")?,
        }
        out.raw_set(index + 1, row)?;
    }
    Ok(out)
}

fn named(lua: &Lua, of: wire::BodyOf) -> mlua::Result<Value> {
    use mlua::IntoLua;
    match of {
        wire::BodyOf::Window(id) => id.into_lua(lua),
        wire::BodyOf::Group(name) => name.into_lua(lua),
    }
}

/// A window by its id, or a group by its name.
fn of_from(of: &Value, call: &str) -> mlua::Result<wire::BodyOf> {
    match of {
        Value::Integer(id) => u64::try_from(*id)
            .map(wire::BodyOf::Window)
            .map_err(|_| mlua::Error::runtime(format!("{call}: {id} is no window"))),
        Value::String(name) => Ok(wire::BodyOf::Group(name.to_string_lossy())),
        other => Err(mlua::Error::runtime(format!(
            "{call} takes a window's id or a group's name, not {}",
            other.type_name()
        ))),
    }
}

/// Refuse a key that is none of `keys`.
fn only(table: &Table, call: &str, keys: &[&str]) -> mlua::Result<()> {
    for pair in table.pairs::<Value, Value>() {
        let (key, _) = pair?;
        let known = match &key {
            Value::String(key) => keys.contains(&&*key.to_string_lossy()),
            _ => false,
        };
        if !known {
            return Err(mlua::Error::runtime(format!(
                "{call} has no `{}`; it takes {}",
                key.to_string().unwrap_or_else(|_| "?".to_owned()),
                keys.join(", ")
            )));
        }
    }
    Ok(())
}

fn number(table: &Table, key: &str) -> mlua::Result<Option<f64>> {
    match table.get::<Option<f64>>(key)? {
        Some(value) if !value.is_finite() => Err(mlua::Error::runtime(format!(
            "`{key}` is {value}, which is no number"
        ))),
        value => Ok(value),
    }
}

/// A number that is nothing or more.
fn amount(table: &Table, key: &str) -> mlua::Result<Option<f64>> {
    match number(table, key)? {
        Some(value) if value < 0.0 => Err(mlua::Error::runtime(format!(
            "`{key}` is {value}: it is nothing or more"
        ))),
        value => Ok(value),
    }
}

fn flag(table: &Table, key: &str) -> mlua::Result<bool> {
    Ok(table.get::<Option<bool>>(key)?.unwrap_or(false))
}

fn rect(table: &Table, key: &str) -> mlua::Result<Option<wire::Rect>> {
    match table.get::<Option<Table>>(key)? {
        Some(rect) => rect_from(&rect),
        None => Ok(None),
    }
}

fn point(table: &Table) -> mlua::Result<wire::Point> {
    Ok(wire::Point {
        x: number(table, "x")?.unwrap_or(0.0),
        y: number(table, "y")?.unwrap_or(0.0),
    })
}

/// A place on a body in shares of its size: its middle when not said.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a share of a size, which the protocol holds as f32"
)]
fn place(table: &Table, key: &str) -> mlua::Result<wire::Pivot> {
    let (x, y) = match table.get::<Option<Table>>(key)? {
        Some(at) => (number(&at, "x")?, number(&at, "y")?),
        None => (None, None),
    };
    Ok(wire::Pivot {
        x: x.unwrap_or(0.5) as f32,
        y: y.unwrap_or(0.5) as f32,
    })
}

fn world(name: String, options: Option<&Table>) -> mlua::Result<wire::World> {
    let Some(options) = options else {
        return Ok(wire::World {
            name,
            ..wire::World::default()
        });
    };
    only(
        options,
        "sol.world",
        &["gravity", "walls", "open", "blocks", "hits_from", "rest_ms"],
    )?;
    let gravity = match options.get::<Option<Table>>("gravity")? {
        Some(gravity) => point(&gravity)?,
        None => wire::Point::default(),
    };
    let open = match options.get::<Option<Table>>("open")? {
        Some(open) => {
            only(
                &open,
                "sol.world's `open`",
                &["top", "right", "bottom", "left"],
            )?;
            wire::OpenSides {
                top: flag(&open, "top")?,
                right: flag(&open, "right")?,
                bottom: flag(&open, "bottom")?,
                left: flag(&open, "left")?,
            }
        }
        None => wire::OpenSides::default(),
    };
    let mut blocks = Vec::new();
    if let Some(list) = options.get::<Option<Table>>("blocks")? {
        for block in list.sequence_values::<Table>() {
            blocks.extend(rect_from(&block?)?);
        }
    }
    Ok(wire::World {
        name,
        gravity,
        walls: rect(options, "walls")?,
        open,
        blocks,
        hits_from: amount(options, "hits_from")?,
        rest_ms: amount(options, "rest_ms")?,
    })
}

const BODY: &[&str] = &[
    "world",
    "mass",
    "fixed",
    "friction",
    "restitution",
    "drag",
    "spin_drag",
    "brake",
    "turns",
    "ghost",
    "upright",
    "springs",
    "max_speed",
    "max_spin",
    "max_angle",
    "area",
    "grip",
    "rect",
];

fn body(of: wire::BodyOf, options: Option<&Table>) -> mlua::Result<wire::Body> {
    let mut body = wire::Body {
        of,
        ..wire::Body::default()
    };
    let Some(options) = options else {
        return Ok(body);
    };
    only(options, "sol.body", BODY)?;
    body.world = options.get::<Option<String>>("world")?.unwrap_or_default();
    body.mass = number(options, "mass")?;
    if body.mass.is_some_and(|mass| mass <= 0.0) {
        return Err(mlua::Error::runtime(
            "sol.body: `mass` is more than nothing",
        ));
    }
    body.fixed = flag(options, "fixed")?;
    body.friction = amount(options, "friction")?;
    body.restitution = amount(options, "restitution")?.unwrap_or(0.0);
    body.drag = amount(options, "drag")?.unwrap_or(0.0);
    body.spin_drag = amount(options, "spin_drag")?.unwrap_or(0.0);
    body.brake = amount(options, "brake")?.unwrap_or(0.0);
    body.turns = flag(options, "turns")?;
    body.ghost = flag(options, "ghost")?;
    body.max_speed = amount(options, "max_speed")?;
    body.max_spin = amount(options, "max_spin")?;
    body.max_angle = amount(options, "max_angle")?;
    body.area = rect(options, "area")?;
    body.rect = rect(options, "rect")?;
    if let Some(upright) = options.get::<Option<Table>>("upright")? {
        only(
            &upright,
            "sol.body's `upright`",
            &["angle", "stiffness", "damping"],
        )?;
        body.upright = Some(wire::BodyUpright {
            angle: number(&upright, "angle")?.unwrap_or(0.0),
            stiffness: amount(&upright, "stiffness")?.unwrap_or(STIFFNESS),
            damping: amount(&upright, "damping")?.unwrap_or(DAMPING),
        });
    }
    if let Some(grip) = options.get::<Option<Table>>("grip")? {
        only(&grip, "sol.body's `grip`", &["stiffness", "damping"])?;
        body.grip = Some(wire::BodyGrip {
            stiffness: amount(&grip, "stiffness")?.unwrap_or(STIFFNESS),
            damping: amount(&grip, "damping")?.unwrap_or(DAMPING),
        });
    }
    if let Some(springs) = options.get::<Option<Table>>("springs")? {
        for each in springs.sequence_values::<Table>() {
            body.springs.push(spring(&each?)?);
        }
    }
    Ok(body)
}

fn spring(each: &Table) -> mlua::Result<wire::BodySpring> {
    only(
        each,
        "a body's spring",
        &["at", "to", "stiffness", "damping", "length"],
    )?;
    let to = match each.get::<Value>("to")? {
        Value::String(name) if name.as_bytes() == b"pointer" => wire::BodyEnd::Pointer,
        Value::Table(to) => match to.get::<Value>("body")? {
            Value::Nil => wire::BodyEnd::Point(point(&to)?),
            other => wire::BodyEnd::Body(wire::BodyPlace {
                of: of_from(&other, "a body's spring")?,
                at: place(&to, "at")?,
            }),
        },
        _ => {
            return Err(mlua::Error::runtime(
                "a body's spring is `to` a point, { x =, y = }, \"pointer\", or another body, \
                 { body =, at = }",
            ));
        }
    };
    Ok(wire::BodySpring {
        at: place(each, "at")?,
        to,
        stiffness: amount(each, "stiffness")?.unwrap_or(STIFFNESS),
        damping: amount(each, "damping")?.unwrap_or(DAMPING),
        length: amount(each, "length")?.unwrap_or(0.0),
    })
}
