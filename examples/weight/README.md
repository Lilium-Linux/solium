# Weight, windows that are things

A window manager for Solium, written in C#, whose windows have weight. Drag
one by `super` and let go of it, and it flies on, pushes what is in its way,
leans from the knock and settles upright. A large window is heavier than a
small one and pushes it aside.

| | |
|---|---|
| `super+return` | open a terminal (`$TERMINAL`, or foot), which comes in from the top |
| `super`+drag | take a window; pulled by a corner it leans, let go of it is thrown |
| `super+t` | the windows tidy themselves onto a grid; again, and they are let go. Dragged onto another's cell, one trades places with it |
| `super+g` | let them fall, and lie where they land; again, and they float |
| `super+space` | toss them all about |
| `super+q` | close the focused window |
| `super+shift+e` | end the session |

## How it works

This program moves nothing. It gives each window a **body**: how heavy it is,
how it slides, what stands it up again, how a hand holds it. The compositor
moves the bodies for every frame it draws, at the monitor's rate, and this
program hears nothing of it until a key is pressed or a window let go of.
"Bodies" in [Writing a window
manager](../../docs/window-managers.md#bodies) says what one is made of.

Tidying is the same body with one thing more in it, a spring to the middle of
its cell, and a motion for its size. So a window in the air is caught by its
spring at the speed it has, and one let go of goes on from where the spring
had it. Every number is at the top of `src/Program.cs` or in `Thing`.

Stopped part of the way, by a crash or a reload, it leaves nothing in the air:
the windows fly on by themselves, and the same program started again takes
them up from where they are.

## Build it, and run it

```sh
cd examples/weight
dotnet build -c Release -o bin
```

and name it in `~/.config/solium/wm.toml`:

```toml
command = ["dotnet", "/path/to/examples/weight/bin/weight-wm.dll"]
```

## The same in Python, with nothing under it

[`falls.py`](falls.py) speaks the same protocol with no package at all, not
even protobuf's: about sixty of its lines write and read the messages. Its
windows fall and pile up; `super+u` throws them up, and `super+o` sends the
focused one round in a circle the script works out itself, frame by frame, on
the [frame clock](../../docs/window-managers.md#the-frame-clock), and lets go
of it at the speed it has.

```toml
command = ["python3", "/path/to/examples/weight/falls.py"]
```

## What it does not do

- A window that leans is clicked where its upright rectangle is, not along
  its leaning edge.
- It has no titlebars, bars or settings of its own: what a window's frame
  looks like is the compositor's default.
