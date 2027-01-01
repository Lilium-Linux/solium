# A monitor for a Sunshine stream

Streams a monitor that exists only for the stream, at the size and refresh of
the tablet, phone or television that connects to
[Sunshine](https://github.com/LizardByte/Sunshine), and takes it away
afterwards. Your own monitors keep what is on them, or are off meanwhile.

In `sunshine.conf`, with the path to where you put the script:

```ini
capture = wlr
output_name = SUNSHINE
global_prep_cmd = [{"do":"/path/to/virtual-monitor.sh start","undo":"/path/to/virtual-monitor.sh stop"}]
```

Sunshine has to run inside the Solium session, or at least with its
`WAYLAND_DISPLAY`: both the capture and `solium msg` ask that display.

To turn your own monitors off for as long as the stream lasts, put
`env VIRTUAL_ALONE=1` before the path in `do`. The top of the script lists its
other settings.

## Which capture

- **`capture = wlr`** is Sunshine's `wlr-screencopy` capture. It takes only
  buffers on the GPU, which Solium offers for a whole monitor, and finds the
  monitor by `output_name`. Nothing is copied through the CPU.
- **`capture = portal`** goes through the desktop portal, with
  `xdg-desktop-portal-wlr`. Which monitor is chosen there, and not by
  `output_name`: set `output_name=SUNSHINE` and `chooser_type=none` in
  xdg-desktop-portal-wlr's own configuration.
- **`capture = kms`** reads what a display connector shows, and this monitor
  has none, so it cannot see it. **`capture = kwin`** is for KWin.

This was read from Sunshine 2026.914's source, and the capture `wlr` asks for
was tried with a test client that asks the same way
(`dev/virtual-monitor-check.sh`). A stream from Sunshine itself has not been
tried yet.

## If a stream ends badly

Sunshine runs `undo` when the application it started is quit, which a client
that only lost its connection has not done. The monitor then stays. With
`VIRTUAL_ALONE=1` your own screens stay off with it, so give yourself a key
first, in `user.lua`:

```lua
sol.bind("super+shift+F12", function()
    require("virtual_monitors").remove("SUNSHINE")
end)
```

Without a key, the same from another VT or over SSH, as the same user, with the
session's own display (its log says which):

```sh
WAYLAND_DISPLAY=wayland-1 solium msg virtual-monitor.remove SUNSHINE
```

`idle` in `config.lua` turns this monitor off with the others when nobody has
touched anything for that long, and a monitor that is off cannot be captured.
Input from the stream counts as touching; a film does not, unless its player
asks the session to stay awake.
