// Weight, a window manager for Solium whose windows are things: they are
// thrown, push each other, lean when they are pulled by a corner and settle
// upright, and tidy themselves onto a grid with a key.
//
// None of the movement is worked out here. Each window is given a body, and
// the compositor moves it, for every frame, whatever this program is doing.
// What is here is what the bodies are made of, and when that changes.

using System;
using System.Collections.Generic;
using System.Linq;
using Solium.Wm;

namespace Weight;

public static class Program
{
    public static int Main() => new Weighted().Run();
}

internal sealed class Weighted : WindowManager
{
    /// <summary>The world every window is in.</summary>
    private const string Desk = "desk";

    /// <summary>What a window falls by with the gravity on, in pixels a second each second.</summary>
    private const double Gravity = 2400;

    /// <summary>The room round a tidied window.</summary>
    private const double Gap = 14;

    /// <summary>The windows, in the order they take the cells of the grid.</summary>
    private readonly List<ulong> _windows = new();

    private bool _falls;
    private bool _tidy;

    protected override IEnumerable<Command> Setup() => new[]
    {
        Commands.Bind(
            ("super+return", "open a terminal"),
            ("super+q", "close the focused window"),
            ("super+t", "tidy the windows onto a grid, or let them go"),
            ("super+g", "let the windows fall, or float"),
            ("super+space", "toss the windows about"),
            ("super+shift+e", "end the session")),
        Commands.Listen("opened", "closed", "dropped", "monitors-changed"),
    };

    protected override void Handle(Batch batch, Answer answer)
    {
        foreach (var each in batch.Events)
        {
            switch (each.KindCase)
            {
                case Event.KindOneofCase.Startup:
                    // Again after a reload, and for one started in the place
                    // of another: what is in the air then stays in the air,
                    // since a body said again keeps its place and its speed.
                    _windows.Clear();
                    _windows.AddRange(Desktop.Stacking.Where(Desktop.Windows.ContainsKey).Reverse());
                    answer.Commands.Add(World());
                    answer.Commands.Add(_windows.Select(Loose));
                    break;
                case Event.KindOneofCase.Opened:
                    answer.Handled = true;
                    answer.Commands.Add(Open(each.Opened));
                    break;
                case Event.KindOneofCase.Closed:
                    _windows.Remove(each.Closed);
                    answer.Commands.Add(_tidy ? Tidy() : Array.Empty<Command>());
                    break;
                case Event.KindOneofCase.Dropped when _tidy:
                    answer.Commands.Add(Swap(each.Dropped));
                    break;
                case Event.KindOneofCase.MonitorsChanged:
                    answer.Commands.Add(World());
                    answer.Commands.Add(_tidy ? Tidy() : Array.Empty<Command>());
                    break;
                case Event.KindOneofCase.Key:
                    answer.Handled = true;
                    answer.Commands.Add(Pressed(each.Key));
                    break;
            }
        }
    }

    private IEnumerable<Command> Pressed(string combo)
    {
        switch (combo)
        {
            case "super+return":
                var terminal = Environment.GetEnvironmentVariable("TERMINAL") ?? "foot";
                return new[] { Commands.Spawn(new[] { terminal }) };
            case "super+q" when Desktop.Focused is { } focused:
                return new[] { Commands.Close(focused.Id) };
            case "super+t":
                _tidy = !_tidy;
                return (_tidy ? Tidy() : _windows.Select(Loose)).Prepend(World());
            case "super+g":
                _falls = !_falls;
                return _windows.Select(id => _tidy ? Held(id) : Loose(id)).Prepend(World());
            case "super+space":
                return _windows.Select((id, at) => Commands.Push(
                    Bodies.Window(id), at % 2 == 0 ? 900 : -900, -1500, at % 2 == 0 ? 90 : -90));
            case "super+shift+e":
                return new[] { Commands.Quit() };
            default:
                return Array.Empty<Command>();
        }
    }

    /// <summary>The room there is, which the bodies are kept in.</summary>
    private Rect Room => Desktop.WorkArea ?? Desktop.Primary?.Area ?? new Rect { W = 1280, H = 720 };

    /// <summary>Nothing falls while it is tidied: a window would hang below its cell.</summary>
    private Command World() => Commands.World(Desk, _falls && !_tidy ? Gravity : 0, Room);

    /// <summary>A window that opens: in at the top of the desk, each a little further along.</summary>
    private IEnumerable<Command> Open(ulong id)
    {
        var room = Room;
        var (w, h) = (Math.Round(room.W * 0.34), Math.Round(room.H * 0.4));
        var along = _windows.Count * 0.29 % 1;
        _windows.Add(id);
        yield return Commands.Place(
            id,
            new Rect { X = room.X + (room.W - w) * along, Y = room.Y + Gap, W = w, H = h },
            tile: false);
        if (_tidy)
        {
            foreach (var command in Tidy())
            {
                yield return command;
            }
            yield break;
        }
        yield return Loose(id);
        yield return Commands.Push(Bodies.Window(id), 0, 700);
    }

    /// <summary>
    /// What a window is made of: as heavy as it is large, slowed by the desk
    /// it slides on, and stood up again by a spring when something has turned
    /// it. Its grip is a spring as well, so one pulled by a corner leans.
    /// </summary>
    private Body Thing(ulong id)
    {
        var mass = Math.Max(Desktop.Windows.TryGetValue(id, out var window) ? window.Rect.W * window.Rect.H / 400_000 : 1, 0.1);
        return new Body
        {
            Of = Bodies.Window(id),
            World = Desk,
            Mass = mass,
            Friction = 0.35,
            Restitution = 0.15,
            Drag = 0.8,
            Brake = _falls ? 0 : 900,
            SpinDrag = 1,
            Turns = true,
            Upright = new BodyUpright { Stiffness = 60, Damping = 9 },
            MaxAngle = 35,
            MaxSpeed = 7000,
            Grip = new BodyGrip { Stiffness = 900 * mass, Damping = 45 * mass },
        };
    }

    private Command Loose(ulong id) => Commands.Body(Thing(id));

    /// <summary>A window on a spring to the middle of its cell, through the others.</summary>
    private Command Held(ulong id)
    {
        var (body, cell) = (Thing(id), Cell(_windows.IndexOf(id)));
        body.Ghost = true;
        body.Brake = 0;
        body.Springs.Add(Bodies.ToPoint(
            cell.X + cell.W / 2, cell.Y + cell.H / 2, 110 * body.Mass, 17 * body.Mass));
        return Commands.Body(body);
    }

    /// <summary>
    /// Every window to its cell. Its size goes there by a motion, about the
    /// middle it has now; where it is stays its body's, which the spring
    /// draws over with whatever speed it had.
    /// </summary>
    private IEnumerable<Command> Tidy()
    {
        for (var at = 0; at < _windows.Count; at++)
        {
            var (id, cell) = (_windows[at], Cell(at));
            if (Desktop.Windows.TryGetValue(id, out var window) && !window.Fullscreen && !window.Maximized)
            {
                var (x, y) = (window.Rect.X + window.Rect.W / 2, window.Rect.Y + window.Rect.H / 2);
                yield return Commands.Place(
                    id,
                    new Rect { X = x - cell.W / 2, Y = y - cell.H / 2, W = cell.W, H = cell.H },
                    Commands.Motion(260, Ease.OutCubic));
            }
            yield return Held(id);
        }
    }

    /// <summary>A tidied window let go of over another's cell trades places with it.</summary>
    private IEnumerable<Command> Swap(Dropped dropped)
    {
        var from = _windows.IndexOf(dropped.Id);
        var to = Enumerable.Range(0, _windows.Count).FirstOrDefault(
            at => Cell(at) is var cell
                && dropped.X >= cell.X && dropped.X < cell.X + cell.W
                && dropped.Y >= cell.Y && dropped.Y < cell.Y + cell.H,
            from);
        if (from < 0 || from == to)
        {
            return Array.Empty<Command>();
        }
        (_windows[from], _windows[to]) = (_windows[to], _windows[from]);
        return Tidy();
    }

    /// <summary>The cell a window has in a grid as near to square as their number allows.</summary>
    private Rect Cell(int at)
    {
        var room = Room;
        var columns = (int)Math.Ceiling(Math.Sqrt(_windows.Count));
        var rows = (_windows.Count + columns - 1) / columns;
        var row = at / columns;
        // A last row that is short shares the width among those in it.
        var across = row == rows - 1 ? _windows.Count - row * columns : columns;
        var (w, h) = ((room.W - Gap) / across, (room.H - Gap) / rows);
        return new Rect
        {
            X = Math.Round(room.X + Gap + w * (at % columns)),
            Y = Math.Round(room.Y + Gap + h * row),
            W = Math.Round(w - Gap),
            H = Math.Round(h - Gap),
        };
    }
}
