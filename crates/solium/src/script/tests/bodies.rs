//! `sol.body`, `sol.world`, `sol.push` and `sol.frame_clock`, as a
//! configuration writes them and the compositor reads them.

use super::*;
use crate::bodies::{End, Of};
use solium_bodies::Vector;

/// Every option reaches the compositor as the body it is made of, and what is
/// left out is the protocol's default.
#[test]
fn a_body_is_read_as_it_is_written() {
    let mut scripts = plain(
        "bodies",
        r#"
        sol.bind("super+a", function()
            sol.world("desk", {
                gravity = { y = 2000 },
                walls = { x = 0, y = 0, w = 1920, h = 1080 },
                open = { bottom = true },
                blocks = { { x = 10, y = 20, w = 30, h = 40 } },
            })
            sol.body(7, { world = "desk" })
            sol.body("pair", {
                world = "desk", mass = 2, turns = true, drag = 3, brake = 900,
                upright = { angle = 90 },
                springs = {
                    { to = { x = 100, y = 200 }, stiffness = 300, damping = 30 },
                    { to = "pointer", at = { x = 0, y = 1 }, length = 50 },
                    { to = { body = 7 } },
                },
                rect = { x = 1, y = 2, w = 3, h = 4 },
            })
            sol.push(7, { x = 10, spin = 180 })
            sol.body_gone(7)
            sol.world_gone("desk")
            sol.frame_clock(true, "DP-1")
            sol.frame_clock(false)
        end)
        "#,
    );
    let commands = scripts.key("super+a", Snapshot::default()).commands;
    let [
        Command::World(name, space),
        Command::Body(plain),
        Command::Body(pair),
        Command::Push { of, speed, spin },
        Command::BodyGone { of: gone, .. },
        Command::WorldGone(world),
        Command::FrameClock { monitor, on: true },
        Command::FrameClock {
            monitor: None,
            on: false,
        },
    ] = commands.as_slice()
    else {
        panic!("{commands:?}");
    };
    assert_eq!((name.as_str(), world.as_str()), ("desk", "desk"));
    assert_eq!(space.gravity, Vector::new(0.0, 2000.0));
    assert_eq!(space.sides, [true, true, false, true]);
    assert_eq!(space.blocks.len(), 1);
    assert_eq!(plain.of, Of::Window(7));
    assert_eq!(plain.stuff, solium_bodies::Stuff::default());
    assert!(plain.springs.is_empty());
    assert_eq!(pair.of, Of::Group("pair".to_owned()));
    assert!((pair.stuff.drag - 3.0).abs() < 1e-9 && pair.stuff.turns);
    let ends: Vec<_> = pair.springs.iter().map(|spring| &spring.to).collect();
    assert!(
        matches!(
            ends.as_slice(),
            [End::Point(_), End::Pointer, End::Body(Of::Window(7), _)]
        ),
        "{ends:?}"
    );
    assert!(pair.rect.is_some());
    assert_eq!((of, gone), (&Of::Window(7), &Of::Window(7)));
    assert_eq!(*speed, Vector::new(10.0, 0.0));
    assert!((spin - std::f64::consts::PI).abs() < 1e-9);
    assert_eq!(monitor.as_deref(), Some("DP-1"));
}

/// A key nobody has, a body of nothing and a number that is none are errors
/// where they are written, and nothing is asked for.
#[test]
fn a_body_written_wrong_is_an_error() {
    let mut scripts = plain(
        "bodies-wrong",
        r#"
        sol.bind("super+a", function()
            local said = {}
            for _, call in ipairs({
                function() sol.body(7, { weight = 2 }) end,
                function() sol.body(nil) end,
                function() sol.body(7, { mass = 0 }) end,
                function() sol.body(7, { drag = -1 }) end,
                function() sol.body(7, { drag = 0 / 0 }) end,
                function() sol.body(7, { springs = { {} } }) end,
                function() sol.world("desk", { wall = {} }) end,
                function() sol.push(7, { z = 1 }) end,
            }) do
                said[#said + 1] = tostring((pcall(call)))
            end
            sol.status(table.concat(said, ","))
        end)
        "#,
    );
    let outcome = scripts.key("super+a", Snapshot::default());
    assert_eq!(
        outcome.status.as_deref(),
        Some("false,false,false,false,false,false,false,false")
    );
    assert!(outcome.commands.is_empty(), "{:?}", outcome.commands);
}

fn plain(name: &str, script: &str) -> Scripts {
    loaded(&format!("solium-{name}-{}", std::process::id()), script).1
}
