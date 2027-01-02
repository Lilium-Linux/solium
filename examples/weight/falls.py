#!/usr/bin/env python3
"""A window manager for Solium in one file of Python, with nothing installed.

Its windows fall to the foot of the screen and lie there. super+u throws them
up; super+o sends the focused one round in a circle that this program works
out, one frame at a time, and lets go of it again; super+return opens a
terminal and super+shift+e ends the session.

The protocol is protobuf, and a library for it is the usual way to speak it.
This does without, to show how little there is to it: a message is a list of
fields, each a number and a value, and the numbers below are the ones in
crates/wm-protocol/proto/solium_wm.proto.
"""

import math
import os
import socket
import struct

solium = socket.socket(fileno=0)  # the compositor, on standard input
stream = solium.makefile("rb")


# --- protobuf, as much of it as this needs


def varint(number):
    out = b""
    while number > 127:
        out += bytes([number & 127 | 128])
        number >>= 7
    return out + bytes([number])


def message(**fields):
    """`f3=value` is field 3: a float a double, an int or a bool a varint,
    text or another message its bytes, and a list each of its values."""
    out = b""
    for name, value in fields.items():
        number = int(name[1:])
        for one in value if isinstance(value, list) else [value]:
            if isinstance(one, float):
                out += varint(number << 3 | 1) + struct.pack("<d", one)
            elif isinstance(one, int):
                out += varint(number << 3) + varint(int(one))
            else:
                one = one.encode() if isinstance(one, str) else one
                out += varint(number << 3 | 2) + varint(len(one)) + one
    return out


def read_varint(data, at):
    number = shift = 0
    while True:
        byte = data[at]
        number |= (byte & 127) << shift
        at, shift = at + 1, shift + 7
        if byte < 128:
            return number, at


def fields(data):
    """A message's fields, in order, as (number, value)."""
    at = 0
    while at < len(data):
        key, at = read_varint(data, at)
        if key & 7 == 0:
            value, at = read_varint(data, at)
        elif key & 7 == 1:
            value, at = struct.unpack_from("<d", data, at)[0], at + 8
        elif key & 7 == 5:
            value, at = struct.unpack_from("<f", data, at)[0], at + 4
        else:
            size, at = read_varint(data, at)
            value, at = data[at : at + size], at + size
        yield key >> 3, value


def send(kind, body):
    whole = message(**{f"f{kind}": body})
    solium.sendall(varint(len(whole)) + whole)


def receive():
    """The next message, as its kind and its bytes."""
    size = shift = 0
    while True:
        byte = stream.read(1)
        if not byte:
            raise SystemExit("the compositor is gone")
        size |= (byte[0] & 127) << shift
        shift += 7
        if byte[0] < 128:
            return next(fields(stream.read(size)))


# --- the window manager

windows = {}  # id: (x, y, w, h)
focused = None
room = (0.0, 0.0, 1280.0, 720.0)
circling = None  # (id, the middle of the circle, when it began, in ms)
RADIUS, TURN_MS = 220.0, 1600.0


def rect(x, y, w, h):
    return message(f1=float(x), f2=float(y), f3=float(w), f4=float(h))


def setup():
    keys = ["super+return", "super+u", "super+o", "super+shift+e"]
    events = ["opened", "closed", "monitors-changed"]
    return [
        message(f4=message(f1=[message(f1=key) for key in keys])),  # declare
        message(f3=message(f1=events)),  # listen
    ]


def world():
    gravity = message(f1=0.0, f2=2400.0)
    return message(f65=message(f1="desk", f2=gravity, f3=rect(*room)))


def body(window):
    spring_up = message(f1=0.0, f2=40.0, f3=8.0)
    return message(
        f67=message(
            f1=message(f1=window), f2="desk", f4=False, f6=0.25, f7=0.3, f10=True, f12=spring_up
        )
    )


def place(window, x, y, w, h):
    return message(f13=message(f1=window, f2=rect(x, y, w, h)))


def push(window, x, y, spin):
    return message(f69=message(f1=message(f1=window), f2=float(x), f3=float(y), f4=float(spin)))


def frame_clock(on):
    return message(f70=message(f2=on))


def change(kind, value):
    global focused, room
    if kind == 1:  # a window, whole
        row = dict(fields(value))
        sides = dict(fields(row.get(2, b"")))
        windows[row[1]] = tuple(sides.get(side, 0.0) for side in (1, 2, 3, 4))
        if row.get(5):
            focused = row[1]
    elif kind == 2:  # one that is gone
        windows.pop(value, None)
    elif kind == 5:  # the work area
        sides = dict(fields(value))
        room = tuple(sides.get(side, 0.0) for side in (1, 2, 3, 4))


def on_circle(at):
    """Where the circling window is at a moment, and its speed a second."""
    _, (x, y), began = circling
    turn = 2 * math.pi * (at - began) / TURN_MS
    fast = 2 * math.pi * RADIUS / TURN_MS * 1000
    return (
        x + RADIUS * math.sin(turn),
        y + RADIUS * math.cos(turn),
        fast * math.cos(turn),
        -fast * math.sin(turn),
    )


def event(kind, value, now):
    """What an event comes to, as commands, and whether it was handled."""
    global circling
    if kind == 1:  # startup
        return [world()] + [body(window) for window in windows], False
    if kind == 3:  # a window opened: in at the top, and down it goes
        w, h = room[2] * 0.3, room[3] * 0.34
        x = room[0] + (room[2] - w) * (len(windows) * 0.37 % 1)
        return [place(value, x, room[1] + 10, w, h), body(value), push(value, 0, 0, 20)], True
    if kind == 29:  # the monitors changed
        return [world()], False
    if kind == 53 and circling:  # a frame is coming: where is it then?
        at = dict(fields(value)).get(3, now)
        x, y, _, _ = on_circle(at)
        _, _, w, h = windows.get(circling[0], (0, 0, 0, 0))
        return [place(circling[0], x - w / 2, y - h / 2, w, h)], False
    if kind != 2:
        return [], False
    key = value.decode()
    if key == "super+return":
        return [message(f37=message(f1=[os.environ.get("TERMINAL", "foot")]))], True
    if key == "super+u":
        return [push(window, 300 - 150 * (window % 5), -1900, 60) for window in windows], True
    if key == "super+shift+e":
        return [message(f53=b"")], True
    if key == "super+o" and circling:
        # Let go of at the speed it has on the circle.
        window, (_, _, fast, down) = circling[0], on_circle(now)
        circling = None
        return [frame_clock(False), body(window), push(window, fast, down, 0)], True
    if key == "super+o" and focused in windows:
        x, y, w, h = windows[focused]
        circling = (focused, (x + w / 2, y + h / 2 - RADIUS), now)
        return [frame_clock(True)], True
    return [], True


while True:
    kind, value = receive()
    if kind == 1:  # hello: the version, and what to begin with
        send(2, message(f1="0.2.1", f2=setup()))
    elif kind == 3:  # a batch: what changed, then what happened
        serial, now, commands, handled = 0, 0.0, [], False
        for number, each in fields(value):
            if number == 1:
                serial = each
            elif number == 2:
                now = each
            elif number == 3:
                change(*next(fields(each)))
            elif number == 4:
                more, mine = event(*next(fields(each)), now)
                commands, handled = commands + more, handled or mine
        send(4, message(f1=serial, f2=handled, f3=commands))
    elif kind == 8:  # reload
        send(9, message(f1=message(f3=setup())))
    elif kind == 10:  # goodbye
        break
