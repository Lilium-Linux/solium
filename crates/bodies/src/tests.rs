//! What the solver promises, each over enough time for it to have gone wrong.

use super::*;

const fn ms(millis: u64) -> Duration {
    Duration::from_millis(millis)
}

/// Something done to a world part of the way through.
type Act = Box<dyn Fn(&mut World, Duration)>;

fn at(x: f64, y: f64) -> State {
    State {
        at: Vector::new(x, y),
        ..State::default()
    }
}

fn moving(x: f64, y: f64, vx: f64, vy: f64) -> State {
    State {
        speed: Vector::new(vx, vy),
        ..at(x, y)
    }
}

const ROOM: Area = Area {
    left: 0.0,
    top: 0.0,
    right: 2560.0,
    bottom: 1440.0,
};

fn room(gravity: f64) -> Space {
    Space {
        gravity: Vector::new(0.0, gravity),
        walls: Some(ROOM),
        ..Space::default()
    }
}

/// Advance to `to` in frames of `frame`, and say whether it was ever asleep.
fn run(world: &mut World, from: Duration, to: Duration, frame: Duration) {
    let mut now = from;
    while now < to {
        now = (now + frame).min(to);
        world.advance(now);
    }
}

fn windows() -> Stuff {
    Stuff {
        turns: true,
        restitution: 0.3,
        ..Stuff::default()
    }
}

/// How much a body has of what its speed and its spin are.
fn live(world: &World) -> f64 {
    world
        .bodies
        .iter()
        .map(|body| {
            let mass = body.stuff.mass;
            0.5 * mass * body.speed.dot(body.speed)
                + 0.5 * mass * body.breadth() * body.spin * body.spin
        })
        .sum()
}

fn scattered(restitution: f64, friction: f64) -> World {
    let mut world = World::new(room(0.0));
    for index in 0..9_u32 {
        let (column, row) = (f64::from(index % 3), f64::from(index / 3));
        let turn = f64::from(index) * 0.7;
        world.put(
            u64::from(index),
            Vector::new(300.0 + 40.0 * row, 180.0 + 60.0 * column),
            Stuff {
                mass: 1.0 + row,
                restitution,
                friction,
                turns: true,
                ..Stuff::default()
            },
            State {
                speed: Vector::new(3000.0 * turn.cos(), 2500.0 * turn.sin()),
                spin: turn - 2.0,
                angle: turn,
                ..at(450.0 + 800.0 * column, 250.0 + 450.0 * row)
            },
            Duration::ZERO,
        );
    }
    world
}

/// **What collides never gains speed from it**: nine boxes thrown about a room
/// with no gravity and nothing to slow them, whatever they give back and
/// however rough they are, never have more of it than they had a step before.
#[test]
fn what_collides_never_gains_speed_from_it() {
    for (restitution, friction) in [(0.0, 0.5), (0.5, 0.0), (1.0, 0.0), (1.0, 0.4), (0.8, 1.0)] {
        let mut world = scattered(restitution, friction);
        let mut had = live(&world);
        let began = had;
        for step in 1..=5_000_u32 {
            world.advance(STEP * step);
            let has = live(&world);
            assert!(
                has <= had * (1.0 + 1e-9) + 1e-6,
                "restitution {restitution}, friction {friction}, step {step}: {had} became {has}"
            );
            had = has;
        }
        if restitution == 1.0 && friction == 0.0 {
            assert!(had > 0.5 * began, "and bouncing keeps it: {began} to {had}");
        }
    }
}

/// **One dropped comes back no higher than it was let go at**, giving all of
/// it back, and to nearly that height.
#[test]
fn one_dropped_comes_back_no_higher() {
    let mut world = World::new(room(3000.0));
    let stuff = Stuff {
        restitution: 1.0,
        ..Stuff::default()
    };
    world.put(
        1,
        Vector::new(400.0, 300.0),
        stuff,
        at(1000.0, 300.0),
        ms(0),
    );
    let (mut highest, mut fell) = (f64::INFINITY, false);
    for step in 1..=10_000_u32 {
        world.advance(STEP * step);
        let y = world.state(1).expect("it is in").at.y;
        fell |= y > 1200.0;
        if fell {
            highest = highest.min(y);
        }
    }
    assert!((299.9..330.0).contains(&highest), "came back to {highest}");
}

/// **A stack comes to rest and stays**: five windows, dropped one on another a
/// little askew, lie still within two seconds, the world asleep, each on the
/// one below it and none through the floor.
#[test]
fn a_stack_comes_to_rest_and_sleeps() {
    let mut world = World::new(room(2500.0));
    for index in 0..5_u32 {
        let up = f64::from(index);
        world.put(
            u64::from(index),
            Vector::new(600.0 - 30.0 * up, 200.0),
            windows(),
            at(1200.0 + 9.0 * up, 1300.0 - 230.0 * up),
            ms(0),
        );
    }
    run(&mut world, ms(0), ms(3_000), ms(4));
    assert!(!world.is_awake(), "{:?}", world.bodies);
    let mut below = ROOM.bottom + 100.0;
    for index in 0..5 {
        let state = world.state(index).expect("it is in");
        assert!(state.resting);
        assert!(
            (below - state.at.y - 200.0).abs() < 2.0,
            "{index} is at {state:?}, and what is under it at {below}"
        );
        assert_eq!(state.angle, 0.0, "{index} lies flat");
        let corner = state.at.y - 100.0;
        assert_eq!(corner, corner.round(), "{index} is on a whole pixel");
        below = state.at.y;
    }
    let rests = world
        .take_told()
        .into_iter()
        .filter(|told| matches!(told, Told::Rest(_)))
        .count();
    assert_eq!(rests, 5, "each is told once");
    assert!(!world.advance(ms(60_000)), "and it costs nothing after");
}

/// **Nothing goes through however fast**: a strip thrown at 50,000 pixels a
/// second at a strip, and one at each wall, stop at them.
#[test]
fn nothing_goes_through_however_fast() {
    let thin = Vector::new(24.0, 400.0);
    for speed in [3_000.0, 12_000.0, 50_000.0] {
        let mut world = World::new(room(0.0));
        world.put(
            1,
            thin,
            Stuff::default(),
            moving(100.0, 700.0, speed, 0.0),
            ms(0),
        );
        let fixed = Stuff {
            fixed: true,
            ..Stuff::default()
        };
        world.put(2, thin, fixed, at(1200.0, 700.0), ms(0));
        // Two coming at each other.
        world.put(
            3,
            thin,
            Stuff::default(),
            moving(1500.0, 700.0, speed, 0.0),
            ms(0),
        );
        world.put(
            4,
            thin,
            Stuff::default(),
            moving(2400.0, 700.0, -speed, 0.0),
            ms(0),
        );
        for step in 1..=1_000_u32 {
            world.advance(STEP * step);
            let x = |id| world.state(id).expect("it is in").at.x;
            assert!(
                x(1) < x(2),
                "speed {speed}, step {step}: {} through {}",
                x(1),
                x(2)
            );
            assert!(x(2) < x(3) && x(3) < x(4), "speed {speed}, step {step}");
            assert!((0.0..=2560.0).contains(&x(4)), "speed {speed}: {}", x(4));
        }
    }
}

/// **A 60 Hz monitor and a 260 Hz one end alike**, and one that draws when it
/// likes: the same throw, the same hand and the same drops, done at the same
/// moments, to the last bit.
#[test]
fn sixty_frames_and_two_hundred_and_sixty_end_alike() {
    let ends = |frame: Duration| {
        let mut world = World::new(room(1800.0));
        let mut stuff = windows();
        stuff.upright = Some(Upright {
            angle: 0.0,
            stiffness: 90.0,
            damping: 12.0,
        });
        for index in 0..4_u32 {
            world.put(
                u64::from(index),
                Vector::new(500.0, 300.0),
                stuff.clone(),
                at(400.0 + 550.0 * f64::from(index), 500.0),
                ms(0),
            );
        }
        // Each done at its own moment, wherever a frame is.
        let hand = |step: u32| Vector::new(400.0 + 3.0 * f64::from(step), 400.0);
        let mut done: Vec<(Duration, Act)> = vec![
            (ms(101), Box::new(move |w, t| w.hold(0, hand(0), t))),
            (
                ms(307),
                Box::new(|w, t| w.let_go(0, Vector::new(2400.0, -900.0), t)),
            ),
            (
                ms(450),
                Box::new(|w, t| w.push(2, Vector::new(-3000.0, -500.0), 3.0, t)),
            ),
        ];
        for step in 1..200_u32 {
            done.push((
                ms(101) + ms(1) * step,
                Box::new(move |w, t| w.hold_to(0, hand(step), t)),
            ));
        }
        done.sort_by_key(|(when, _)| *when);
        let mut now = ms(0);
        let mut done = done.into_iter().peekable();
        while now < ms(900) {
            now = (now + frame).min(ms(900));
            while let Some((when, doing)) = done.next_if(|(when, _)| *when <= now) {
                world.advance(when);
                doing(&mut world, when);
            }
            world.advance(now);
        }
        (0..4)
            .map(|id| world.state(id).expect("it is in"))
            .collect::<Vec<_>>()
    };
    let slow = ends(Duration::from_nanos(16_666_667));
    assert_eq!(slow, ends(Duration::from_nanos(3_846_153)));
    assert_eq!(slow, ends(ms(13)));
    assert!(
        slow.iter().any(|state| state.speed.length() > 1.0),
        "{slow:?}"
    );
}

/// **What is drawn is between two steps**, so a frame that falls anywhere
/// shows a body where it is then and not where it was at the last step.
#[test]
fn what_is_drawn_is_between_two_steps() {
    let mut world = World::new(Space::default());
    world.put(
        1,
        Vector::new(200.0, 200.0),
        Stuff::default(),
        moving(0.0, 0.0, 1000.0, 0.0),
        ms(0),
    );
    let mut last = None;
    for frame in 2..60_u64 {
        let now = Duration::from_micros(frame * 3_846);
        world.advance(now);
        let x = world.state(1).expect("it is in").at.x;
        if let Some(last) = last {
            let moved: f64 = x - last;
            assert!((moved - 3.846).abs() < 1e-6, "frame {frame} moved {moved}");
        }
        last = Some(x);
    }
}

/// **Under a hand it is under the hand**, at once, and thrown it goes on at
/// the speed of the throw.
#[test]
fn one_thrown_goes_on_at_the_speed_of_the_hand() {
    let mut world = World::new(Space::default());
    world.put(
        1,
        Vector::new(400.0, 300.0),
        Stuff::default(),
        at(500.0, 500.0),
        ms(0),
    );
    world.hold(1, Vector::new(450.0, 400.0), ms(0));
    for step in 1..=100_u32 {
        let now = ms(1) * step;
        world.advance(now);
        world.hold_to(1, Vector::new(450.0 + 2.0 * f64::from(step), 400.0), now);
        let state = world.state(1).expect("it is in");
        assert_eq!(state.at, Vector::new(500.0 + 2.0 * f64::from(step), 500.0));
    }
    world.let_go(1, Vector::new(2000.0, 0.0), ms(100));
    world.advance(ms(200));
    let state = world.state(1).expect("it is in");
    assert!((state.at.x - 900.0).abs() < 1e-6, "{state:?}");
    assert!((state.speed.x - 2000.0).abs() < 1e-6, "{state:?}");
}

/// **One held by its top leans into the way it is pulled**, and hangs
/// straight again once the hand is still.
#[test]
fn one_held_by_its_top_leans_and_settles() {
    let mut world = World::new(room(2500.0));
    let stuff = Stuff {
        spin_drag: 4.0,
        ..windows()
    };
    world.put(1, Vector::new(600.0, 400.0), stuff, at(600.0, 500.0), ms(0));
    world.hold(1, Vector::new(600.0, 310.0), ms(0));
    let mut leant: f64 = 0.0;
    for step in 1..=3_000_u32 {
        let now = ms(1) * step;
        world.advance(now);
        let gone = 4.0 * f64::from(step.min(200));
        world.hold_to(1, Vector::new(600.0 + gone, 310.0), now);
        leant = leant.max(world.state(1).expect("it is in").angle);
    }
    // Pulled to the right by its top, its foot is left behind: clockwise.
    assert!((0.1..1.2).contains(&leant), "leant {leant}");
    let angle = world.state(1).expect("it is in").angle;
    assert!(angle.abs() < 0.02, "and hangs straight: {angle}");
}

/// **A spring brings a body to its point and it stays there**, as stiff and as
/// heavy as anyone asks, never further off than it began; one to the pointer
/// follows it; and one between two bodies draws them together.
#[test]
fn springs_bring_bodies_to_where_they_pull() {
    for (stiffness, damping, mass) in [(170.0, 26.0, 1.0), (1e9, 0.0, 1.0), (4000.0, 30.0, 0.01)] {
        let mut world = World::new(Space::default());
        let stuff = Stuff {
            mass,
            tethers: vec![Tether {
                from: Vector::ZERO,
                to: End::Point(Vector::new(900.0, 400.0)),
                stiffness,
                damping,
                length: 0.0,
            }],
            ..Stuff::default()
        };
        world.put(1, Vector::new(300.0, 200.0), stuff, at(200.0, 400.0), ms(0));
        for step in 1..=3_000_u32 {
            world.advance(STEP * step);
            let off = (world.state(1).expect("it is in").at.x - 900.0).abs();
            assert!(off <= 700.0 + 1e-6, "{stiffness}: {off} at {step}");
        }
        let state = world.state(1).expect("it is in");
        assert!((state.at.x - 900.0).abs() < 1.0, "{stiffness}: {state:?}");
        assert!(!world.is_awake(), "{stiffness} sleeps");
    }
    let tied = |to| Stuff {
        tethers: vec![Tether {
            from: Vector::ZERO,
            to,
            stiffness: 200.0,
            damping: 28.0,
            length: 0.0,
        }],
        collides: false,
        ..Stuff::default()
    };
    let mut world = World::new(Space::default());
    world.put(
        1,
        Vector::new(300.0, 200.0),
        tied(End::Pointer),
        at(0.0, 0.0),
        ms(0),
    );
    let to_first = tied(End::Body(1, Vector::new(0.0, 300.0)));
    world.put(
        2,
        Vector::new(300.0, 200.0),
        to_first,
        at(900.0, 0.0),
        ms(0),
    );
    run(&mut world, ms(0), ms(3_000), ms(4));
    assert!(!world.is_awake());
    world.set_pointer(Vector::new(640.0, 480.0), ms(3_000));
    assert!(world.is_awake(), "the pointer wakes it");
    run(&mut world, ms(3_000), ms(7_000), ms(4));
    let (one, two) = (world.state(1).expect("in"), world.state(2).expect("in"));
    assert!(
        (one.at - Vector::new(640.0, 480.0)).length() < 2.0,
        "{one:?}"
    );
    assert!(
        (two.at - one.at - Vector::new(0.0, 300.0)).length() < 2.0,
        "{two:?}"
    );
}

/// **One sliding on a table stops**, where its speed and the table say, and is
/// told to have come to rest; drag alone slows it for ever and it is asleep
/// all the same.
#[test]
fn one_sliding_comes_to_a_stop() {
    let mut world = World::new(Space::default());
    let stuff = Stuff {
        brake: 2000.0,
        ..Stuff::default()
    };
    world.put(
        1,
        Vector::new(300.0, 200.0),
        stuff,
        moving(0.0, 0.0, 2000.0, 0.0),
        ms(0),
    );
    run(&mut world, ms(0), ms(2_000), ms(4));
    let state = world.state(1).expect("it is in");
    // v² / 2a.
    assert!((state.at.x - 1000.0).abs() < 4.0, "{state:?}");
    assert!(!world.is_awake());
    assert_eq!(world.take_told(), [Told::Rest(1)]);
}

/// **One that stands up again does, on a table too**, which would otherwise
/// hold it at a lean its spring is too weak to move.
#[test]
fn a_table_holds_nothing_leaning_that_stands_up() {
    let mut world = World::new(Space::default());
    let stuff = Stuff {
        brake: 900.0,
        turns: true,
        upright: Some(Upright {
            angle: 0.0,
            stiffness: 60.0,
            damping: 9.0,
        }),
        ..Stuff::default()
    };
    world.put(1, Vector::new(600.0, 400.0), stuff, at(500.0, 500.0), ms(0));
    world.push(1, Vector::new(300.0, 0.0), 3.0, ms(0));
    run(&mut world, ms(0), ms(300), ms(4));
    assert!(world.state(1).expect("it is in").angle > 0.1, "it leans");
    run(&mut world, ms(300), ms(4_000), ms(4));
    let state = world.state(1).expect("it is in");
    assert!(state.angle.abs() < 1e-3, "{state:?}");
    assert!(!world.is_awake());
}

/// **What they meet is told once**, with what it was and how fast, and not for
/// every step they lie there.
#[test]
fn a_meeting_is_told_once() {
    let mut world = World::new(room(2000.0));
    world.put(
        1,
        Vector::new(400.0, 300.0),
        Stuff::default(),
        at(1000.0, 300.0),
        ms(0),
    );
    run(&mut world, ms(0), ms(2_000), ms(4));
    let told = world.take_told();
    let [
        Told::Hit {
            body: 1,
            with: With::Wall(Side::Bottom),
            speed,
            at,
        },
        Told::Rest(1),
    ] = told[..]
    else {
        panic!("{told:?}");
    };
    // It fell from 450 to 1440.
    assert!(
        (speed - (2.0 * 2000.0 * 990.0f64).sqrt()).abs() < 20.0,
        "{speed}"
    );
    assert!((at.y - 1440.0).abs() < 5.0, "{at:?}");
}

/// **Leaving its area is told, and coming back.**
#[test]
fn leaving_its_area_is_told() {
    let mut world = World::new(Space::default());
    let stuff = Stuff {
        area: Some(ROOM),
        ..Stuff::default()
    };
    world.put(
        1,
        Vector::new(300.0, 200.0),
        stuff,
        moving(2400.0, 700.0, 1000.0, 0.0),
        ms(0),
    );
    run(&mut world, ms(0), ms(400), ms(4));
    assert_eq!(world.take_told(), [Told::Left(1)]);
    world.push(1, Vector::new(-2000.0, 0.0), 0.0, ms(400));
    run(&mut world, ms(400), ms(1_000), ms(4));
    assert_eq!(world.take_told(), [Told::Back(1)]);
}

/// **Said anew, a body goes on from where it is**, at the speed it has; taken
/// out, it says both, and what lay on it falls.
#[test]
fn one_said_anew_goes_on_and_one_taken_out_says_how_it_moved() {
    let mut world = World::new(room(2000.0));
    let size = Vector::new(400.0, 200.0);
    world.put(1, size, Stuff::default(), at(1000.0, 1340.0), ms(0));
    world.put(2, size, Stuff::default(), at(1000.0, 1140.0), ms(0));
    run(&mut world, ms(0), ms(1_000), ms(4));
    assert!(!world.is_awake());
    let heavy = Stuff {
        mass: 4.0,
        ..Stuff::default()
    };
    world.push(2, Vector::new(900.0, 0.0), 0.0, ms(1_000));
    world.advance(ms(1_050));
    let before = world.state(2).expect("it is in");
    world.put(2, size, heavy, at(0.0, 0.0), ms(1_050));
    assert_eq!(world.state(2).expect("it is in"), before, "nothing jumps");
    let out = world.take(1, ms(1_050)).expect("it was in");
    assert!((out.at.x - 1000.0).abs() < 60.0);
    run(&mut world, ms(1_050), ms(3_000), ms(4));
    let fallen = world.state(2).expect("it is in");
    assert!((fallen.at.y - 1340.0).abs() < 1.0, "{fallen:?}");
}

/// **One larger than its room lies still in it** rather than being pushed from
/// both sides for ever.
#[test]
fn one_larger_than_its_room_lies_still() {
    let mut world = World::new(room(1000.0));
    world.put(
        1,
        Vector::new(3000.0, 1600.0),
        windows(),
        at(1300.0, 700.0),
        ms(0),
    );
    run(&mut world, ms(0), ms(3_000), ms(4));
    assert!(!world.is_awake(), "{:?}", world.bodies);
}

/// **Ones put in over each other come apart without leaving the room**: windows
/// opened one after another where the last is still falling are in it from the
/// first frame to the last, and none is thrown by it.
#[test]
fn ones_put_in_each_other_stay_in_the_room() {
    let mut world = World::new(Space {
        walls: Some(Area {
            left: 0.0,
            top: 0.0,
            right: 1920.0,
            bottom: 1080.0,
        }),
        gravity: Vector::new(0.0, 2400.0),
        ..Space::default()
    });
    let (w, h) = (576.0, 367.0);
    let stuff = Stuff {
        restitution: 0.25,
        drag: 0.3,
        turns: true,
        upright: Some(Upright {
            angle: 0.0,
            stiffness: 40.0,
            damping: 8.0,
        }),
        ..Stuff::default()
    };
    let opens = [(0, 497.0), (200, 994.0), (400, 148.0), (700, 645.0)];
    let mut id = 0;
    for now in 0..4_000 {
        for (_, x) in opens.iter().filter(|(at, _)| *at == now) {
            id += 1;
            let middle = at(x + w / 2.0, 10.0 + h / 2.0);
            world.put(id, Vector::new(w, h), stuff.clone(), middle, ms(now));
            world.push(id, Vector::ZERO, 0.35, ms(now));
        }
        world.advance(ms(now));
        for id in 1..=id {
            let state = world.state(id).expect("it is in");
            let reach = Vector::new(w / 2.0, h / 2.0) * 0.7;
            assert!(
                state.at.x > reach.x
                    && state.at.x < 1920.0 - reach.x
                    && state.at.y > reach.y
                    && state.at.y < 1080.0 - reach.y,
                "{id} at {now} ms: {state:?}"
            );
            assert!(state.speed.length() < 2300.0, "{id} at {now} ms: {state:?}");
        }
    }
    assert!(!world.is_awake());
}

/// **A hand that holds still lets the world sleep**, with the body in it and
/// however often it is said to be where it is, and the next move of it wakes
/// it: a button held down costs no frames.
#[test]
fn a_hand_that_holds_still_lets_the_world_sleep() {
    for grip in [None, Some((900.0, 45.0))] {
        let mut world = World::new(room(0.0));
        let upright = Some(Upright {
            angle: 0.0,
            stiffness: 60.0,
            damping: 9.0,
        });
        let stuff = Stuff {
            grip,
            upright,
            ..windows()
        };
        world.put(1, Vector::new(400.0, 300.0), stuff, at(600.0, 600.0), ms(0));
        world.hold(1, Vector::new(450.3, 500.0), ms(0));
        let mut hand = Vector::new(450.3, 500.0);
        let mut still = 0;
        for step in 1..1500_u32 {
            let now = ms(u64::from(step) * 4);
            if step < 50 {
                hand.x += 1.1;
            }
            world.hold_to(1, hand, now);
            still += u32::from(!world.advance(now));
        }
        assert!(still > 500, "{grip:?}: only {still} passes slept");
        assert!(world.hand(1).is_some(), "and it is in the hand still");
        let told = world.take_told();
        assert!(!told.contains(&Told::Rest(1)), "{told:?}");
        let before = world.state(1).expect("a body");
        assert!(!before.resting);
        if grip.is_none() {
            let on = Turn::by(before.angle).back(before.at - hand);
            let off = (on - Vector::new(149.7, 100.0)).length();
            assert!(off < 1e-6, "under the hand where it was taken: {on:?}");
        }
        world.hold_to(1, hand + Vector::new(30.0, 0.0), ms(6000));
        assert!(world.advance(ms(6004)), "and a move wakes it");
        run(&mut world, ms(6004), ms(7000), ms(4));
        let moved = world.state(1).expect("a body").at.x - before.at.x;
        assert!((moved - 30.0).abs() < 2.0, "it went {moved}");
    }
}

/// **A hand however fast pushes what is in its way, and does not pass
/// through it**: a mouse reports a place a frame, and the whole of the way
/// between two of them is gone over.
#[test]
fn a_body_in_a_fast_hand_goes_through_nothing() {
    for (frame, speed) in [(4, 6_000.0), (16, 6_000.0), (16, 20_000.0), (16, 40_000.0)] {
        let mut world = World::new(room(0.0));
        let size = Vector::new(200.0, 200.0);
        world.put(1, size, Stuff::default(), at(200.0, 600.0), ms(0));
        world.put(2, size, Stuff::default(), at(700.0, 600.0), ms(0));
        world.hold(1, Vector::new(200.0, 600.0), ms(0));
        let mut x = 200.0;
        let mut now = ms(0);
        while x < 1800.0 {
            now += ms(frame);
            x += speed * f64::from(u32::try_from(frame).expect("small")) / 1e3;
            world.hold_to(1, Vector::new(x, 600.0), now);
            world.advance(now);
            let other = world.state(2).expect("a body").at.x;
            assert!(other > x.min(2300.0), "at {speed} past it: {x} and {other}");
        }
    }
}

/// **What falls is not still, however slowly it begins to**: where things
/// weigh next to nothing, one let go of and one at the top of its throw still
/// come down.
#[test]
fn what_falls_slowly_does_not_stop_in_the_air() {
    for (gravity, speed) in [(10.0, 0.0), (30.0, -60.0)] {
        let mut world = World::new(room(gravity));
        let start = moving(600.0, 1200.0, 0.0, speed);
        world.put(1, Vector::new(400.0, 300.0), windows(), start, ms(0));
        run(&mut world, ms(0), ms(30_000), ms(4));
        let y = world.state(1).expect("a body").at.y;
        assert!((y - 1290.0).abs() < 1.0, "it hangs at {y}");
        assert!(!world.is_awake(), "and sleeps there");
    }
}
