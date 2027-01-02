-- Every setting the configuration can reach, in one place.
--
-- Values were scattered across the layout scripts as local constants, which is
-- hardcoding written in a scripting language. A setting nobody can find is not
-- a setting. Nothing here needs the compositor rebuilt.
--
-- Don't edit this file: an install replaces it, and it is also the defaults.
-- Write only what you want changed in ~/.config/solium/user.lua
-- ($XDG_CONFIG_HOME/solium/user.lua when that is set) and it is merged over
-- these:
--
--     return {
--         gap = 4,
--         pane = "reactive",
--         tiling = { split = 0.618 },
--     }
--
-- Nested tables merge key by key, so `tiling = { split = ... }` keeps the
-- animations below it. Lists are replaced whole, because a list of widths with
-- one entry changed is a different list, not a longer one.
--
-- Not here yet, because nothing reads them from this file
-- ([#159](https://github.com/Lilium-Linux/solium/issues/159)):
--
--   * The key held to drag a window: SOLIUM_DRAG_MODIFIER. Natural
--     scrolling moved out of this list in #157: it is `input`'s
--     per-device-type `natural_scroll` below, which is what
--     SOLIUM_FORM_FACTOR's own guess ("a laptop has a touchpad") was really
--     standing in for. Whether focus follows the pointer moved into `focus`
--     below with #219, which needed it per mode.
--   * The terminal `super+return` opens: SOLIUM_TERMINAL, or bind
--     `super+return` yourself in `bindings` below.
--   * The overview's animations, fixed in `lua/overview.lua` at 260 ms in and
--     200 ms out.
--   * How long a closing window takes to fade, fixed in the compositor at
--     190 ms.

local defaults = {
    -- Desktop touch policy, implemented by touch.lua. Each action is optional;
    -- a mobile configuration may turn them all off or omit require("touch").
    touch = { focus = true, move = true, resize = true, click = true },

    -- Space between windows and around the work area, in logical pixels.
    gap = 12,

    -- The wallpaper.
    --
    -- The one that ships is the default; a path replaces it, and `false`
    -- turns it off. Turn it off if you run `swaybg`, `hyprpaper` or a shell
    -- that draws its own -- a layer surface on the background layer is drawn
    -- over this one, so leaving both on means paying for a picture nobody
    -- sees.
    --
    --     wallpaper = "~/Pictures/whatever.png",
    --     wallpaper = false,
    --
    -- A *list* gives each workspace its own background, and it travels with
    -- that workspace: `workspaces.lua` puts it in the same selection as the
    -- desk's windows, so one animation carries both and the wallpaper stops
    -- being left behind when you switch.
    --
    --     wallpaper = { "~/Pictures/one.png", "~/Pictures/two.png" },
    --
    -- Fewer pictures than workspaces cycles. It costs a scene per desk on
    -- every monitor, built when it is declared, and one screen-sized
    -- rasterisation per desk you have actually visited, per monitor, which is
    -- why a single image stays a single static surface: every desk sharing one
    -- picture makes a wallpaper that slides pixel-identical to one that does
    -- not, so it would be memory spent on nothing to look at.
    --
    -- `~` is expanded. The image is cropped to fill the screen rather than
    -- fitted, so nothing is letterboxed.
    --
    -- What actually draws it is `lua/wallpaper.lua` and `qml/wallpaper.qml`,
    -- and that is the more interesting part: there is no wallpaper code in the
    -- compositor at all. It is a short script around one `sol.surface` call,
    -- which draws any QML scene at any layer on any monitor -- so a bar, a
    -- dock or a heads-up display is the same call with a different layer. Copy
    -- `qml/wallpaper.qml` to ~/.config/solium/qml/ and the background can be a
    -- gradient, a shader or a clock. `super+shift+r` reloads it. A copy that
    -- still shows `source` needs the picture named by its path here: the
    -- shipped one is found beside the shipped QML, not beside yours.
    wallpaper = "solium",

    -- A shell: the bar, the dock, the launcher.
    --
    -- A shell is a project of its own, with its own repository, and it runs
    -- here as your configuration: its QML is hosted in the compositor's own
    -- engine, beside the window frames. Name its root file:
    --
    --     shell = { scene = "~/.config/solium/shell/shell.qml" },
    --
    -- `false`, the default, hosts none. `~` is expanded. It is drawn once on
    -- every monitor, over the windows, across the whole monitor, and each
    -- instance reads its own monitor as `Solium.monitor`. `on = "primary"`,
    -- or a connector name, draws one instead. It takes the pointer only
    -- where its items take input, and the windows under it get the rest
    -- (`a_press_where_the_shell_draws_nothing_reaches_the_window_under_it`).
    -- See `the_shell_scene_is_read_from_the_configuration` and
    -- `the_shell_is_on_every_monitor_unless_the_configuration_names_one`.
    -- SOLIUM_SHELL_SCENE overrides this, because that is set per run.
    -- `super+shift+r` picks up a change. See docs/shell-boundary.md for
    -- installing one and for what the compositor provides to a shell it
    -- hosts.
    --
    -- Its bar keeps the windows out of its strip by saying so in the scene,
    -- `Solium.surface.reserve.bottom: 48`, and quick settings growing out
    -- of it move no window. See `a_panel_growing_out_of_the_bar_moves_no_window`.
    --
    -- `outside_click`: what a press outside an open popup of the shell does,
    -- after closing it: "swallow" (macOS and iOS do this), or "pass" to also
    -- click what is under it. A table names popups by their grab's name:
    --
    --     outside_click = { default = "swallow", ["tray-menu"] = "pass" },
    --
    -- See `the_shell_takes_its_outside_click_from_the_configuration` and
    -- `a_press_outside_a_grab_dismisses_it_and_is_swallowed_by_default`.
    --
    -- What it asks for, `Solium.send("windows.focus", { id: ... })` in its
    -- QML, reaches `sol.on("surface", ...)`, and `lua/actions.lua` has the
    -- compositor do the window actions. See
    -- `windows_focus_from_a_scene_focuses_the_window`.
    --
    -- `keyboard.bindings`: while the shell holds the keyboard (a search
    -- field, a password), which compositor bindings still work:
    -- "except_claimed" (the default; every binding but the keys the field
    -- claims), "all", or "none" (every key but the Ctrl+Alt escapes goes to
    -- the shell). See `the_shell_takes_its_keyboard_bindings_from_the_configuration`
    -- and `a_claimed_key_reaches_the_scene_and_not_its_binding`.
    --
    -- A layer-shell bar (Waybar and the like) needs nothing here: it is an
    -- ordinary client, and you start it as one.
    shell = {
        scene = false,
        on = "every-monitor",
        outside_click = "swallow",
        keyboard = { bindings = "except_claimed" },
    },

    -- The keyboard: its xkb layouts (`layout`, `variant`, `options`, `model`,
    -- `rules`, `active`), the locks (`caps`, `num`), the repeat rate, and the
    -- keyboard pill.
    --
    -- No xkb name is set here, and that means "whatever the session already
    -- said". Every name below is an xkb name, and leaving one out makes
    -- xkbcommon fall back to the matching `XKB_DEFAULT_*` environment
    -- variable -- which is where a display manager or a `~/.profile` usually
    -- puts it, and which worked before any of this existed. Naming one here
    -- takes precedence.
    --
    --     keyboard = {
    --         layout  = "us,ua",
    --         variant = ",",
    --         options = "grp:alt_shift_toggle,compose:ralt",
    --         model   = "pc105",
    --     },
    --
    --   layout    a comma-separated list. The first is the one you start in;
    --            the log line `keyboard` says what the session ended up with.
    --   variant   one per layout, in the same order, and blank for "plain".
    --            "us,ua" with ",dvorak" is US ordinary and Ukrainian Dvorak.
    --   options   xkb options, comma separated. `grp:` ones switch layout and
    --            are handled inside the keymap, so they work without the
    --            compositor being involved. `compose:ralt` gives a compose
    --            key, which is the nearest thing to an input method until
    --            #26 lands.
    --   model     rarely worth setting; "pc105" is assumed by the rules.
    --   rules     the xkb rules, rarer still. Blank, like the others, falls
    --            back to the environment.
    --   active    which of the layouts is live, counting from 1. A number past
    --            the last layout is warned about and changes nothing.
    --   caps      Caps Lock on or off, and `num` the same for Num Lock: `num =
    --            true` here turns Num Lock on when the session starts and
    --            again at every reload. Set by pressing the keymap's own key
    --            inside the compositor, so the layout stays where it was.
    --
    -- The repeat rate is the compositor's own, not xkb's, so no environment
    -- variable reaches it and this is the only place it can be set:
    --
    --   repeat_rate    repeats per second after the delay. 25 is the default.
    --   repeat_delay   milliseconds held before repeating starts. 200.
    --
    -- `super+shift+k` cycles the layouts, and it is one call of the same
    -- function, so a binding of your own can switch them the same way:
    --
    --     sol.bind("super+shift+k", function()
    --         local kb = sol.keyboard()
    --         sol.keyboard{ active = kb.active % #kb.layouts + 1 }
    --     end)
    --
    -- `sol.keyboard()` with no argument returns the layout names, which one is
    -- active and its names (`layout_name`, "Russian", and `layout_short`,
    -- "RU"), whether Caps Lock and Num Lock are on, and the repeat settings.
    -- `sol.on("keyboard", function(state, changed) end)` hears the layout or a
    -- lock change, however it changed, and a hosted scene or a pane style
    -- reads the same in QML as the `Keyboard` singleton.
    keyboard = {
        -- The keyboard pill: a small capsule near where you are typing that
        -- says Caps Lock is on (`⇪`) or which layout you just switched to
        -- (`EN`, `RU`), after the one macOS shows. It is configuration and
        -- not a compositor feature -- `lua/keyboard_indicator.lua` is its
        -- policy and reads this table; the QML draws it from the data the
        -- compositor publishes, in Theme's accent -- so it is the example to
        -- copy for anything of your own that reacts to the keyboard or the
        -- caret. Delete `require("keyboard_indicator")` from `init.lua` and
        -- it is gone. See docs/ricing.md, "The keyboard pill".
        indicator = {
            -- Where it is drawn:
            --   "pane"     inside the window, just below the text field's
            --              caret, or above it when there is no room. Each
            --              shipped pane style draws it with one line,
            --              `KeyboardPillLayer {}`, and moves, scales and fades
            --              it with the window. A style of your own without
            --              that line draws none. A window drawn with no frame
            --              -- fullscreen, or any window under
            --              `pane = "none"` -- gets the
            --              "surface" pill at its caret instead.
            --   "surface"  on a surface of its own over everything, at the
            --              caret on screen, moved after it as the
            --              application says its caret has moved.
            --   false      nowhere; `indicator = false` says the same.
            -- The caret is known only from applications that say where it
            -- is, through the `text-input-v3` protocol; for the rest, see
            -- `fallback`.
            show = "pane",
            -- Which changes show it: switching layout, Caps Lock, Num Lock.
            -- A lock's pill stays while the lock is on and goes the moment it
            -- is off; a layout's goes after `duration`, and hands back to the
            -- lock's if one is on.
            on = { layout = true, caps = true, num = false },
            -- Show Caps Lock's pill again when a text field is focused while
            -- Caps Lock is on, as macOS does. Only while `on.caps` is true.
            caps_on_focus = true,
            -- With no caret to go to -- an application that says nothing about
            -- one, or no text field focused -- "surface" draws it on the
            -- focused window's monitor, and false draws nothing.
            fallback = "surface",
            -- Where on the monitor that is: "bottom", "center" or "top",
            -- centred across it.
            position = "bottom",
            -- How long a layout's pill stays, in milliseconds.
            duration = 1200,
        },
    },

    -- The keys, and what they do.
    --
    -- The shipped bindings are `sol.bind` calls in `init.lua`, and `init.lua`
    -- is the session's entry point -- so until #117 the only way to add one
    -- key was to write your own copy of that file and adopt two hundred lines
    -- of layout wiring, mode setup and terminal detection along with it, or to
    -- edit a file the next update overwrites. Neither of those is a setting.
    -- This table is: it is merged over these defaults exactly as `tiling` and
    -- `scrolling` are, so a `user.lua` holding nothing but a binding is a
    -- complete configuration.
    --
    --     bindings = {
    --         ["super+b"]       = "firefox",
    --         ["super+shift+s"] = { "sh", "-c", "grim -g \"$(slurp)\"" },
    --         ["super+n"]       = function() sol.spawn("kitty", "-e", "nvim") end,
    --         ["super+g"]       = false,
    --     },
    --
    -- Four forms, each the shortest way to write what it means:
    --
    --   a string    a command line, split on spaces. The common case is a
    --               program and no arguments, and that should read like one.
    --   a list      the same, already split, for an argument with a space in
    --               it -- the shell quoting above is one argument, not three.
    --   a function  anything else. The whole `sol` API is in scope, so this is
    --               a binding in exactly the sense `init.lua`'s are.
    --   false       unbind. A shipped binding you do not want is otherwise
    --               unremovable, and binding it to a function that does
    --               nothing is not the same thing: the compositor would still
    --               swallow the key.
    --
    -- A list can also say how its key behaves, in named fields beside the
    -- command (#224):
    --
    --     ["XF86AudioRaiseVolume"] = { "pamixer", "-i", "5", repeating = true, locked = true },
    --
    --   repeating   while the key is held, run it again at `keyboard`'s
    --               repeat delay and rate, as the shipped volume and
    --               brightness keys do.
    --   locked      fire at the lock screen as well, as those and the media
    --               keys do. There it may run programs, but nothing it asks of
    --               a window or a workspace, or to end the session, happens.
    --               At Solium's own lock screen, a key that types a character
    --               goes into the password instead, whatever is bound to it.
    --
    -- A binding here replaces the shipped one whole, what it asked for
    -- included: a volume key rebound as a string does not repeat.
    --
    -- The combination is written the way you would say it and normalised by
    -- the compositor, so `super+shift+q` and `Shift+Super+Q` are one binding.
    --
    -- **A binding here replaces a shipped one on the same combination, rather
    -- than being an error.** Two reasons, the second deciding. The first is
    -- consistency: `sol.bind` has always let the later call win, so a clash
    -- refusing *here* would make this table alone behave unlike the primitive
    -- underneath it.
    -- The second is that refusing would permit adding a binding and forbid
    -- changing one, and changing one is what people come here to do: `super+q`
    -- closing a window is a choice, not a law, and "you may not rebind it"
    -- leaves editing `init.lua` as the only way -- which is the fault this
    -- section exists to remove.
    --
    -- Replacing is not the same as replacing quietly. `solium --check` prints
    -- every binding this table produced, marks the ones that took a shipped
    -- combination over, and lists the ones it removed, so a clash you did not
    -- intend costs a line of output rather than an afternoon wondering why a
    -- key stopped working.
    --
    -- Applied by `lua/bindings.lua`, from the last line of `init.lua`, because
    -- that ordering *is* the replacement -- "the later call wins" only puts
    -- these last if they are read last. In your own `init.lua`, keep
    -- `require("bindings")` last for the same reason.
    --
    -- One thing this cannot check: a combination is whatever you press, so
    -- there is no list of valid names to compare yours against. `super+whoops`
    -- binds successfully and never fires. `--check` prints what was bound,
    -- which is the only honest answer available -- read it and look for the
    -- key you meant. The documentation's Key bindings page lists every
    -- binding that ships, and what each does.
    --
    -- `super+return` opens SOLIUM_TERMINAL, or else the first terminal that
    -- is installed. There is no setting for it yet (#159), so to choose one
    -- here, bind the key: `["super+return"] = "foot"`.
    --
    -- The keys that get around a desktop by direction (#150) are replaced here
    -- like any other. They ship in `direction.lua` and `modes.lua`:
    --
    --   super+arrows, super+h/j/k/l          focus the window that way
    --   super+shift+arrows,                  move it that way, and at a
    --     super+shift+h/j/l, super+alt+k     screen's edge onto the next one
    --   super+f                              fullscreen, and back
    --   super+shift+m                        maximised, and back
    --   super+shift+space                    float over the layout, and back
    --   super+m                              minimize (focusing it brings it
    --                                        back; see `minimize` below)
    --
    -- Up on k is super+alt+k because super+shift+k cycles the keyboard layout
    -- (`init.lua`). What a direction does is the layout's: see `tiling.move`
    -- below, and docs/modes.md. Pressed with either half of `us,ru` live:
    -- `the_direction_and_window_keys_fire_while_russian_is_active`.
    --
    -- `super+ctrl+l` locks the session (`init.lua`), as `lock` below says.
    --
    --     bindings = {
    --         ["super+ctrl+h"] = function() sol.focus_direction("left") end,
    --     },
    bindings = {},

    -- The pointer.
    --
    -- Empty means "whatever the session already said", exactly as `keyboard`
    -- above does and for the same reason: `XCURSOR_THEME` and `XCURSOR_SIZE`
    -- are what GTK, Qt and every other toolkit on this machine follow. A
    -- display manager or a `~/.profile` usually sets them, and a compositor
    -- that quietly overrode them would be the one thing on screen drawing a
    -- different pointer from everything else.
    --
    --     cursor = { theme = "Adwaita", size = 24 },
    --     cursor = { scene = "~/.config/solium/cursor/Cursor.qml", size = 32 },
    --     cursor = { hide_on_touch = false },
    --
    --   hide_on_touch
    --           on unless it is `false`: a finger on a touchscreen hides the
    --           pointer, and a mouse or touchpad that moves, clicks or scrolls
    --           shows it again where it is, as does a program's virtual
    --           pointer. With a touchscreen and no pointer device there is no
    --           pointer until one is plugged in and moves. While hidden it is
    --           drawn nowhere, captures included, and no window or bar under
    --           it keeps a hover look; a drag or a menu holding it keeps it.
    --           A pen changes nothing. With no touchscreen this does nothing.
    --           A seat's own `cursor` may say otherwise.
    --   scene   a QML scene to draw the pointer with, configured the way
    --           `shell.scene` is: a path (`~` is expanded), or a name looked
    --           for in ~/.config/solium/qml/ and then the shipped QML. It is
    --           drawn for every shape, ahead of any theme, and reads
    --           `Solium.cursor`: the shape asked for (`default`, `text`,
    --           `pointer`, `ew-resize`...), `shown`, `pressed`, `velocity`, `scale`
    --           and `size`. It sets `Solium.cursor.hotspot` on its root, and
    --           is as big as its root says, so a glow can reach past `size`.
    --           It may animate. An X11 window's standard cursors (`left_ptr`,
    --           `xterm`, `hand2`...) are drawn by it too. A window that draws
    --           its own cursor, or hides it as a game does, still does over
    --           its own surface.
    --           `SOLIUM_QML_CURSOR=<file>` is the scene for one run, over this.
    --           docs/ricing.md has an example.
    --   theme   the name of an XCursor theme -- a directory under ~/.icons,
    --           ~/.local/share/icons or /usr/share/icons. `ls /usr/share/icons`
    --           lists the ones this machine has. Naming one here takes
    --           precedence over `XCURSOR_THEME`.
    --   size    how big the pointer is, in *logical* pixels, between 8 and
    --           256. Multiplied by each monitor's scale, so 24 is 24 pixels on
    --           a 1x screen and 48 device pixels on a 2x one -- which is why a
    --           single number is still right on a desk with monitors at
    --           different scales. Takes precedence over `XCURSOR_SIZE`.
    --           Outside that range it is ignored, with a line in the log, and
    --           the next source has its turn -- not clamped, because a pointer
    --           three pixels across is as hard to find as no pointer at all
    --           and nobody meant to ask for one.
    --
    -- So the order is: what is written here, then the environment, then 24
    -- logical pixels and no theme at all.
    --
    -- **No theme is not a missing pointer.** Solium draws its own from
    -- `qml/cursor.qml`, and that is what you get with no scene and no theme
    -- set here, nothing in the environment, or a theme named that turns out
    -- not to be installed -- the log says which. It is a white arrow with a
    -- dark outline, in fixed colours rather than the theme's, because a
    -- pointer has to read over whatever a client drew, and it is one arrow
    -- for every shape. A scene that would not load is drawn as no scene is,
    -- with a line in the log, and a reload tries it again.
    --
    -- A shape your theme does *not* have is the one case that does not reach
    -- it. Applications name the cursor they want -- an I-beam over text, a
    -- resize arrow on an edge -- and a theme is free to have drawn only some
    -- of them; the missing ones fall back to that theme's own arrow, so a
    -- themed session stays wholly themed rather than mixing two designs.
    --
    -- Applied on reload, so trying a theme or a scene out is `super+shift+r`;
    -- a scene whose files changed is built again then. The compositor call is
    -- `sol.cursor_theme(...)`; `sol.cursor()` is a different function that
    -- answers with where the pointer is.
    cursor = {},

    -- What an application drags: a file out of a file manager, a tab, a piece
    -- of text. Solium draws the icon the application gives it, where the
    -- application puts it, and everything here is off: a drag is exactly under
    -- the pointer, or the finger, and is gone when it is let go.
    --
    --     drag = {
    --         anchor = "pointer",
    --         opacity = 0.9,
    --         pick_up = { scale = 0.8 },
    --         tilt = {},
    --         refused = {},
    --         scene = { behind = "~/.config/solium/drag/Halo.qml", margin = 40 },
    --     },
    --
    --   anchor    what of the icon the pointer holds: "client" (the default),
    --             where the application put it; "pointer", its top-left
    --             corner; "centre"; or { x = 0.5, y = 1 }, a share of its
    --             width and height.
    --   scale     how big it is drawn, 1 its own size; and `opacity`, 0 to 1.
    --             `pick_up`, `drop` and `refused` are measured from these.
    --   pick_up   how it comes, as { duration = 160, easing = "outCubic",
    --             scale = 1, opacity = 0 }: from that share of its size and
    --             opacity to all of it, in milliseconds.
    --   follow    a spring it follows the hand on, { stiffness = 420,
    --             damping = 41 }. Without one it is at the hand in every
    --             frame, which is what feels right for anything that has to
    --             be aimed.
    --   tilt      how it leans with its speed: { turn = 18, lean = 6,
    --             speed = 1600, perspective = 800, stiffness = 180,
    --             damping = 27 }. `turn` is how many degrees it turns away in
    --             depth, and `lean` how many it swings in its own plane, at
    --             `speed` logical pixels a second and faster; `perspective` is
    --             how near the eye is, and the spring is how it comes upright.
    --   drop      how it goes when it is taken, as `pick_up` in reverse:
    --             { duration = 160, easing = "outCubic", scale = 1,
    --             opacity = 0 }.
    --   refused   how it goes when it is not, or is called off, the same with
    --             `duration` 320; with `back`, true unless it says false, it
    --             flies back to where it was picked up.
    --   scene     QML scenes of yours drawn with it, as `cursor.scene` names
    --             one: { behind = ..., front = ..., replace = ..., margin = 0 },
    --             `replace` in the icon's place, each as big as the icon and
    --             `margin` more on every side. A name alone is `front`. They
    --             read `Solium.drag`: its `state`, `action`, `mimeTypes`,
    --             size, speed and progress, and never what is dragged. They
    --             are drawn for a drag that has no icon too.
    --   size      the box of a drag that has no icon, { w = 64, h = 64 }.
    --   wait      how long, in milliseconds, an application has to put its icon
    --             where it belongs before the icon is drawn wherever it is. An
    --             application can only say so once the drag has begun, and it is
    --             a frame or so; drawn before that, an icon is seen to jump
    --             into place. 0 draws it at once.
    --
    -- An empty table, `tilt = {}`, is all of its defaults, and `false` is none
    -- of it. Effects go on a drag by a rule with `part = "drag"`
    -- (`effects/rules.lua`), and `sol.on("drag_and_drop", ...)` hears one.
    -- docs/ricing.md, "Your own drag", has an example of all of it.
    drag = {
        anchor = "client",
        scale = 1,
        opacity = 1,
        pick_up = false,
        follow = false,
        tilt = false,
        drop = false,
        refused = false,
        scene = false,
        wait = 50,
    },

    -- How QML -- the frames, the pointer, the wallpaper -- is rendered.
    --
    --   renderer        "auto" renders on the GPU when a trial render in a
    --                   separate process passes, and in software when it
    --                   fails or times out, or when this build's last GPU
    --                   start in the compositor did not work (see
    --                   dev/README.md); nested, it is software. "gpu"
    --                   skips the trial and "software" never uses the GPU.
    --                   Anything else warns and means "auto". `--qml <mode>`,
    --                   then SOLIUM_QML, then SOLIUM_QML_GPU override this.
    --   probe_timeout   how long the trial may take, in milliseconds, before
    --                   it is killed and QML renders in software.
    --   buffers         on the GPU, how big the buffer a scene (a window's
    --                   frame, a bar, the wallpaper) is drawn into is. Each
    --                   side is rounded up to a whole number of `step`
    --                   pixels (0 to 1024), so a window being resized draws
    --                   its frame into the buffer it has until it outgrows
    --                   it, rather than into a new one on every frame; 0
    --                   gives every size a buffer exactly its size, a new
    --                   one at every size, which costs a few milliseconds a
    --                   frame through a resize. Once a size has held, a
    --                   buffer `shrink` steps or more larger than its scene
    --                   on a side (2 to 64) is replaced by a snug one.
    --
    -- Read when the compositor starts; a reload does not change it, because
    -- Qt cannot change scene graph once started. The last log line that
    -- begins "QML renderer:" says which one this session got, and why. Tests:
    -- `qml/renderer.rs` and `the_shipped_configuration_asks_for_auto`.
    qml = {
        renderer = "auto",
        probe_timeout = 5000,
        buffers = { step = 128, shrink = 2 },
    },

    -- The monitors.
    --
    -- Empty means "work it out": every connected screen is driven, left to
    -- right in the order the kernel enumerated the connectors, top edges
    -- aligned. That is right about half the time, and wrong in a way you can
    -- see and fix in one line.
    --
    --     monitors = {
    --         { name = "DP-1", mode = "2560x1440@260", vrr = true, primary = true },
    --         { name = "DP-2", mode = "2560x1440@75", right_of = "DP-1", align = "end" },
    --         { name = "DP-3", above = "DP-1", transform = "90" },
    --         { name = "HDMI-A-1", enabled = false },
    --     },
    --
    -- `name` is the connector name; `solium --probe` prints the ones this
    -- machine has, and a name nothing answers to gets a line in the log rather
    -- than being ignored. Everything else is optional:
    --
    --   right_of, left_of, above, below   beside another monitor, by name.
    --                                     Prefer this to x and y: it does not
    --                                     go stale when a resolution changes,
    --                                     and a chain resolves whatever order
    --                                     you write the list in.
    --
    --   align = "start" | "centre"        which way the *other* axis lines up
    --         | "end"                     when placed beside something taller
    --                                     or wider. "centre" is the default.
    --                                     A 1080p beside a 1440p leaves 360
    --                                     rows belonging to no screen, and
    --                                     this decides which end they are at
    --                                     -- which is where the pointer will
    --                                     catch on the way past.
    --
    --   x, y                              the top-left corner outright, in the
    --                                     one global space every monitor is a
    --                                     window onto. `y` is how much lower
    --                                     one screen sits than another, which
    --                                     is what a monitor on a taller desk
    --                                     actually needs.
    --
    --   mode = "2560x1440@260"            resolution and refresh rate. The
    --                                     refresh is optional -- "2560x1440"
    --                                     alone means the fastest mode at that
    --                                     size. A table `{ w = , h = ,
    --                                     refresh = }` does the same thing, for
    --                                     generating a configuration rather
    --                                     than writing one.
    --
    --                                     Three words also work:
    --                                       "best"       the highest refresh at
    --                                                    the preferred
    --                                                    resolution. The
    --                                                    default.
    --                                       "preferred"  exactly what the
    --                                                    monitor's EDID says,
    --                                                    refresh included --
    --                                                    for one that is
    --                                                    unstable at its
    --                                                    fastest.
    --                                       "widest"     the largest
    --                                                    resolution, fastest at
    --                                                    that size.
    --
    --                                     "best" is not "preferred": the
    --                                     EDID's preferred *flag* names a
    --                                     resolution and usually pairs it with
    --                                     a pedestrian 60 Hz. A 260 Hz panel
    --                                     reports 2560x1440@60 as preferred,
    --                                     and taking that literally drives a
    --                                     fast display slowly and makes every
    --                                     animation look worse than it is.
    --
    --                                     A mode the monitor does not have
    --                                     warns and falls back; `--probe` says
    --                                     how many each one offers.
    --
    --   vrr = true                        variable refresh rate, where the
    --                                     monitor and the driver both offer it
    --                                     -- FreeSync, G-Sync compatible,
    --                                     Adaptive-Sync. The display's refresh
    --                                     follows what is actually being drawn
    --                                     instead of the other way round, which
    --                                     is what removes the tear and the
    --                                     stutter on anything that cannot hold
    --                                     a steady frame rate. Left alone by
    --                                     default, because it interacts badly
    --                                     with some panels at low frame rates
    --                                     (visible flicker) and that is not a
    --                                     thing to turn on for somebody.
    --
    --   vrr = "fullscreen"                the same, but only while a fullscreen
    --                                     window has the monitor to itself: a
    --                                     game's frames set the refresh, and
    --                                     the desktop keeps the panel's own.
    --                                     `fullscreen.rules` says which
    --                                     applications do not.
    --
    --   vrr_modeset = "on" | "off"        what "fullscreen" is on a display
    --                                     that goes dark for a moment at every
    --                                     switch, as some do over HDMI: on for
    --                                     good, the default, or off. The log
    --                                     says when this is what you have.
    --
    --   vrr_cursor = "commit" | "frame"   under variable refresh, the pointer
    --                                     over a game: each move a frame of its
    --                                     own, the default, or kept for the
    --                                     game's next, so that the refresh
    --                                     follows the game alone.
    --
    --   hdr = true                        drive it in HDR: ten bits a channel,
    --                                     PQ and BT.2020, where the monitor,
    --                                     the driver and the GPU all do it.
    --                                     `solium --probe` says what the
    --                                     monitor offers. Anything that cannot
    --                                     is named in the log and the monitor
    --                                     stays as it was. Off by default: the
    --                                     desktop itself gains nothing, and a
    --                                     monitor's HDR mode often locks its
    --                                     own brightness and colour menus.
    --
    --   sdr_white = 203                   with `hdr`, how bright the white of
    --                                     everything that is not HDR is, in
    --                                     nits. The one to change if the
    --                                     desktop looks dim or glaring beside
    --                                     what it was; a reload applies it
    --                                     with nothing going dark.
    --
    --   max_nits = 1000                   with `hdr`, the brightest the panel
    --   min_nits = 0.05                   gets and the darkest, over what its
    --                                     EDID says, which is often nothing
    --                                     and sometimes wrong. Light past
    --                                     `max_nits` is cut off there.
    --
    --   bit_depth = 10                    ten bits a channel without HDR, for
    --                                     smoother gradients where the
    --                                     monitor takes them; 8 by default,
    --                                     and always 10 with `hdr`.
    --
    --   transform = "90"                  rotation, anticlockwise, as degrees:
    --                                     "normal", "90", "180", "270", or the
    --                                     same with a "flipped-" prefix. A
    --                                     rotated monitor's work area is
    --                                     portrait, so every layout follows it
    --                                     without knowing about it.
    --
    --   enabled = false                   do not drive it. It also frees its
    --                                     CRTC for another screen, which
    --                                     matters on a card with more
    --                                     connectors than CRTCs.
    --
    --   primary = true                    the monitor a layer-shell surface
    --                                     that names no output goes on, and
    --                                     the one a hosted shell
    --                                     (`shell.on = "primary"`) or a
    --                                     `sol.surface` (`on = "primary"`) is
    --                                     drawn on when told to. Without this
    --                                     it is the first monitor -- stable,
    --                                     but not a choice anybody made.
    --
    --   scale = 2                         how many device pixels to a logical
    --                                     one. Everything doubles in size: a
    --                                     window, a titlebar, the pointer, and
    --                                     the compositor's own QML is
    --                                     rasterised at that many pixels
    --                                     rather than stretched.
    --
    --                                     Left out, it is worked out from the
    --                                     panel's own size -- 2x above 192 dpi,
    --                                     which is the number GNOME and KDE
    --                                     both use, and 1x below. That puts a
    --                                     13" 4K laptop at 2x and a 27" 4K at
    --                                     1x, and the second of those is
    --                                     genuinely a matter of taste, which
    --                                     is why this is settable. `--probe`
    --                                     and the log both print the dpi it
    --                                     measured.
    --
    --                                     Fractional values work; between 0.5
    --                                     and 8. A fraction outside that is
    --                                     warned about and the scale worked
    --                                     out instead, as far likelier a typo
    --                                     than a request; a whole number
    --                                     outside it, such as 0 or 10, is
    --                                     worked out instead with no warning.
    --
    --   virtual = true                    a monitor with no connector, made
    --                                     because it is here: `name` is any
    --                                     you like, and `mode` its size and
    --                                     refresh outright, 1920x1080@60
    --                                     without one. It is laid out, holds
    --                                     windows and workspaces and takes
    --                                     every other key here as any monitor
    --                                     does, and is seen by capturing it:
    --                                     a screen share, a recording, a
    --                                     stream to a tablet. Nothing is
    --                                     drawn for it while nothing does.
    --                                     Left out, or `enabled = false`, it
    --                                     is gone and its windows come home.
    --                                     To have one only for a while, from
    --                                     a script: `solium msg
    --                                     virtual-monitor.add`, in
    --                                     `virtual_monitors.lua`.
    --
    -- `super+shift+r` applies a change to any of these without ending the
    -- session. A new `mode`, `vrr`, `hdr` or `transform` on a monitor already lit
    -- lights it again, as unplugging it and plugging it back in would, so it
    -- goes dark for a moment; the placement keys, `scale` and `primary` move
    -- nothing but what they say. A program can arrange them too: see
    -- `output_management` below.
    --
    -- A monitor plugged in while the session runs is driven with its entry
    -- here, and one unplugged leaves its windows on the monitors that remain.
    --
    -- A monitor can also be turned *off* without being taken out: it keeps
    -- its place, its work area and its windows, and only the display goes
    -- dark. Three things do it -- `idle` below, `sol.monitor_power` from a
    -- binding, and any client speaking `wlr-output-power-management`, which is
    -- `wlopm` and `swayidle` driving it. Any key, click, scroll, touch or
    -- motion turns every screen back on, and is delivered as usual: the first
    -- key typed at a lock screen that went dark is part of the password.
    --
    --     sol.bind("super+F12", function() sol.monitor_power("all", "off") end)
    --
    -- `sol.monitors()` says which are off, as `power = "on"` or `"off"`.
    monitors = {},

    -- When nobody is at the machine.
    --
    -- Solium tells idle daemons how long it has been left alone
    -- (`ext-idle-notify`) and lets a video player, a call or a game say "not
    -- now" (`idle-inhibit`). This is the part it does itself, so that no
    -- daemon is needed for the screens to go dark at night.
    idle = {
        -- Seconds without a key, a click, a touch or the pointer moving
        -- before the session is locked, the way `lock` below says: Solium's
        -- own lock screen, or your `lock.command`. 0 never does.
        --
        -- Five minutes, before the screens go dark, so a machine left alone
        -- is locked with no daemon to install and the screen that goes dark
        -- is the lock screen. The same inhibitors as below hold it off: a
        -- film is not locked half way through.
        lock_after = 300,

        -- Seconds without a key, a click, a touch or the pointer moving
        -- before every screen is turned off. 0 never does.
        --
        -- Ten minutes: GNOME blanks at five, but dims the screen first and
        -- Solium does not, so here the first sign is the screen going dark.
        -- Anything that plays holds an idle inhibitor, and while one is on a
        -- screen this waits -- a film does not go dark -- and starts again
        -- from when it lets go, so the next film in a playlist does not
        -- start in the dark. Nothing holds it off behind the lock screen,
        -- which goes dark like anything else.
        --
        -- Running `swayidle` instead? Set this and `lock_after` to 0 and give
        -- it the screens:
        --
        --     swayidle -w timeout 300 'swaylock -f' \
        --                 timeout 600 'wlopm --off \*' resume 'wlopm --on \*' \
        --                 before-sleep 'swaylock -f'
        screens_off_after = 600,

        -- How often, in milliseconds, a window on a screen that is off is
        -- still told it may draw. Throttled rather than stopped: a program
        -- that waits for that inside its swap would otherwise stop dead for
        -- as long as the screen is dark. 0 stops it, which is what sway does.
        --
        -- The same wait lets go of a frame a program queued behind a fifo
        -- barrier (`wp_fifo_v1`, a Vulkan swapchain in FIFO mode) that no
        -- refresh has reached: one on a dark screen, or hidden. 0 holds it
        -- until a refresh does.
        off_frame_interval = 1000,

        -- Answer the other way programs ask for the screens to stay on:
        -- `org.freedesktop.ScreenSaver` on the session bus, which is what
        -- Chrome and Firefox call during a film instead of the Wayland idle
        -- inhibitor. Such an inhibitor holds the blank above off -- and
        -- `swayidle`'s timeouts -- like one on a window in view, goes when
        -- the program that took it closes or crashes, and holds nothing
        -- behind the lock screen. false leaves the name to whoever else wants
        -- it. Nested, it is owned only on the bus SOLIUM_SESSION_BUS names.
        dbus_inhibit = true,
    },

    -- Applications' notifications (#346).
    --
    -- Solium answers `org.freedesktop.Notifications` on the session bus, so
    -- what `notify-send`, a mail client or a browser sends comes to it, and a
    -- shell draws it: a scene reads `Notifications.banners` and
    -- `Notifications.history`, and Lua hears `sol.on("notifications")`. A
    -- program that already has the name (mako, dunst, another desktop's
    -- shell) keeps it, and Solium waits its turn. Nested, it is owned only on
    -- the bus SOLIUM_SESSION_BUS names.
    notifications = {
        serve = true,

        -- How long a banner stays when its sender leaves it to the server, in
        -- milliseconds, by urgency; 0 is never. A banner's time stops while
        -- it is held, while the session is locked and while the screens are
        -- off, so nothing is missed by someone who is not there.
        timeouts = { low = 5000, normal = 7000, critical = 0 },

        -- How many notifications are kept once their banner ends, with their
        -- actions still working. 0 keeps none.
        history = { max = 200 },
    },

    -- The tray (#363).
    --
    -- Solium answers `org.kde.StatusNotifierWatcher` on the session bus, so
    -- the icons Steam, Discord, Telegram and the rest put in a tray come to
    -- it, and a shell draws them: a scene reads `Tray.items`, each with its
    -- menu for the shell to draw, and Lua hears `sol.on("tray")`. A program
    -- that already has the name (another desktop's panel) keeps it, and
    -- Solium waits its turn. Nested, it is owned only on the bus
    -- SOLIUM_SESSION_BUS names.
    tray = {
        serve = true,
    },

    -- Media (#379).
    --
    -- Solium follows the MPRIS players on the session bus (mpv, Spotify,
    -- Firefox and the rest), so a shell shows what is playing from `Media`
    -- and the media keys below reach the player with no `playerctl`; Lua
    -- hears `sol.on("media")`. The active player is the one playing, else
    -- the last that played. Nested, players are followed only on the bus
    -- SOLIUM_SESSION_BUS names.
    media = {
        watch = true,
        -- Players left out, by the part of their bus name after
        -- `org.mpris.MediaPlayer2.` (an instance's `.instance42` suffix
        -- included). playerctld repeats whichever player it saw last, so it
        -- would show every player twice.
        ignore = { "playerctld" },
        -- How often, in milliseconds, a playing player's `position` moves on
        -- in a scene; 0 moves it only when the player says where it is.
        position_interval_ms = 1000,
    },

    -- The night light (#69): the screens warmed in the evening.
    --
    -- Set in the display's own gamma table, so it costs no frame, is in no
    -- screenshot and no shared screen, and is the same warmth on a monitor in
    -- HDR. A program that does the same (gammastep, wlsunset) has the monitors
    -- it asks for, and this leaves them to it. Nested there is no such table,
    -- and `sol.night_light().available` is false.
    --
    -- With no `from` and `to` it is night for as long as it is enabled. By
    -- hand: `sol.act("night_light.set", { on = "toggle" })`, which stands
    -- until the next of the two hours.
    night_light = {
        enabled = false,
        temperature = 4000,     -- kelvins at night; 6500 is a screen as it is
        day = 6500,             -- and by day, while this is enabled
        -- from = "21:30",      -- local time
        -- to = "06:30",
        ease_ms = 1800000,      -- how slowly dusk and dawn come, from each hour
        switch_ms = 1000,       -- how long turning it on or off by hand takes
        -- How long one small step of dusk may wait for a moment when a screen
        -- has nothing to draw, before it takes one refresh from it.
        patience_ms = 60000,
    },

    -- How the machine is held, for a tablet or a laptop that folds: `Sensors`
    -- in a scene and `sol.sensors()` here, with `sol.on("sensors", fn)` when
    -- the orientation, the light or what is close to it is another. Those are
    -- iio-sensor-proxy's, and a machine without it has none.
    --
    -- The lean itself (`Sensors.tiltX`, `tiltY`, `tiltZ`, `acceleration`,
    -- `rotation`) is read many times a second, and only when it has a rate.
    sensors = {
        motion_hz = 0,          -- 60 for a parallax that follows a hand
        smooth_ms = 120,        -- how long the lean takes to follow one
        still = 0.004,          -- how far it moves, of 1, before a scene is told
        -- The monitor that turns as the machine is turned, such as "eDP-1".
        -- rotate = "eDP-1",
    },

    -- Audio (#347): Solium reads PipeWire itself, so a shell's slider is
    -- live and a volume key's change is known to be the key's.
    audio = {
        -- The loudest the volume keys, a slider or a script may set, as
        -- `wpctl` shows it: 1.0 is 100%. Up to 1.5 amplifies past it.
        max = 1.0,
        -- How far a volume key moves it.
        step = 0.05,
    },

    -- Commands a configuration runs and reads back (#472):
    -- `sol.run({ argv }, { done = ... })`. These are the defaults for what a
    -- call leaves out; a call's own `timeout` or `max_output` wins.
    run = {
        -- How long a command may run, in milliseconds, before it is killed
        -- with every process it started. Above 0.
        timeout = 30000,
        -- How many bytes of each of stdout and stderr are kept. Past it the
        -- stream is closed, and the result says `truncated`. 0 or more.
        max_output = 1048576,
    },

    -- Files a configuration reads, and the state it keeps (#473):
    -- `sol.read(path, function(data, err) ... end)`, which reads on a thread
    -- of its own, never on the compositor's, and to the end, so `/proc` and
    -- `/sys` files work; and `sol.store(name, defaults)`, a table saved to
    -- `$XDG_STATE_HOME/solium/state/<name>.json`.
    files = {
        -- How many bytes a read takes at most. A longer file is not read:
        -- its function gets `nil, "longer than files.max_read"`. 0 or more.
        max_read = 4194304,
        -- How often, in milliseconds, each store is compared with what was
        -- last saved, and saved when it changed. Above 0.
        store_interval = 1000,
        -- How many bytes of a store's file are read. A larger file is taken
        -- for a broken one: the store starts from its defaults, and the file
        -- is moved to `<name>.json.broken`. 0 or more.
        store_max = 1048576,
    },

    -- A window that is an item of a scene too: a player that opens out of the
    -- bar's music widget, an application that opens out of its icon. Both
    -- have one name, the item as `Solium.morph.name: "music"`, the window in
    -- `sol.window("music", { ..., morph = "music" })`, in a window rule's
    -- `morph = "music"`, or from `sol.morph(id, "music")`. The window then
    -- comes out of the item as one body, and goes back into it when it is
    -- closed or minimized. With no such window none of this is used.
    morph = {
        -- How long the way there and the way back take, in milliseconds: a
        -- fast start and a long soft end, and turned round part of the way
        -- it goes on from where it is, as fast as it was going.
        open = 380,
        back = 280,
        -- Between which shares of the way, 0 at the item and 1 at the
        -- window, the two pictures blend: near the item, and for a short
        -- while.
        -- `whole` between them is where the item's picture is wholly there,
        -- over the window's: half way when it is left out. Near `from`, the
        -- window turns into the item slowly, all the way there.
        blend = { from = 0.12, to = 0.4 },
        -- How far its height is ahead of its width on the way, 0 to 1. What
        -- stands beside a picture in the item and beneath it in the window
        -- is then soon beneath it. 0 is straight there.
        lead = 0.5,
        -- How far the body leans half way, in degrees, its side nearer the
        -- item away from you, and from how far it is seen, in logical
        -- pixels. 0 degrees keeps it flat; it is flat at both ends always.
        tilt = 16,
        perspective = 1400,
    },

    -- The clipboard of the session in a scene of yours (#369): a field there
    -- pastes what an application copied, and the other way round, with
    -- nothing to set up. What is dragged from an application onto a scene is
    -- read by the same limit.
    clipboard = {
        -- How many bytes of a text a scene takes at most. A longer one is
        -- left where it is: nothing is pasted. 0 or more.
        max_text = 4194304,
    },

    -- The window manager, which this configuration runs in, is a program of
    -- its own: the compositor tells it what happens and waits for what it
    -- answers. These are how long.
    wm = {
        -- How long, in milliseconds, an event's answer is waited for. After
        -- that the compositor goes on by itself (a bound key is not typed
        -- into the focused window, a new window is placed plainly), applies
        -- the answer when it comes, and waits for no other until the window
        -- manager has caught up. One frame at 260 Hz. Above 0.
        --
        -- What comes many times a frame (a finger, a drag, a timer) is not
        -- waited for where it happens. It goes out with the rest of the
        -- loop's pass, and a frame about to be drawn waits this long for the
        -- answer, once; not at all after a batch that took longer.
        ask_ms = 4,
        -- The hard deadline, in milliseconds. A window manager that says
        -- nothing for `strikes` of them running, while an event waits for
        -- its answer, has stopped: it is ended and started again, with every
        -- window where it was, and a problem says so. Each listener of this
        -- configuration is stopped at 100 ms by itself, so this is for one
        -- that is stuck. Also how long its last word is waited for: the
        -- stores it saves before a reload, and as the compositor ends.
        -- Above 0.
        hard_ms = 1000,
        -- How many hard deadlines running. A whole number, 1 or more.
        strikes = 3,
        -- How many times a window manager that stopped, or went, is started
        -- again within `restart_window_s` seconds. One stop more, and the
        -- shipped configuration runs in its place, reading nothing of yours,
        -- until you reload; and if that stops as often, nothing does. A
        -- whole number, 0 or more; the window above 0.
        restarts = 3,
        restart_window_s = 60,
        -- How long, in milliseconds, a configuration may take to load again
        -- on a reload. Above 0.
        load_ms = 10000,
    },

    -- More than one person at this machine, or an agent working beside you:
    -- a pointer and a keyboard each, with its own focus, in the one session.
    -- Each row is one more of them, beside the first, which has every device no
    -- row names:
    --
    --   seats = {
    --       { name = "guest",
    --         devices = { { name = "trackball" }, { name = "k380" } },
    --         cursor = { theme = "Bibata-Modern-Amber", size = 32 } },
    --       { name = "agent", programs = true, bindings = false },
    --   },
    --
    --   name      what applications know it by. One of its own; a row without
    --             is left out. A reload keeps what has the same name.
    --   devices   its mice, touchpads and keyboards, named as in
    --             `input.devices`: part of the `name`, `vendor`, `product`. A
    --             touchscreen is always the first's.
    --   cursor    its pointer: `theme`, `size` and `scene`, as in `cursor`.
    --             What is left out is as `cursor` has it.
    --   bindings  whether its keys and buttons run the bindings. true when
    --             left out. They act on the window that seat has: `super+q`
    --             closes the one its person is in.
    --   programs  whether a program may move it, through the virtual pointer
    --             and keyboard protocols (wtype, wlrctl, `solium-mcp`, a
    --             remote desktop). false when left out.
    --
    -- And `programs = true` beside the rows lets a program move the first one:
    -- your own pointer and keyboard. A program that names a seat it may not
    -- move is given the first it may. Nothing a program does wakes a screen or
    -- holds off the idle lock, and under the lock it does nothing; every
    -- keyboard of a person's types the password there.
    --
    -- Some applications know one seat only and hear nobody else: Chromium and
    -- what is built on it among them. An input method is the first's.
    seats = { programs = false },

    -- libinput device settings: tap-to-click, scrolling, acceleration and the
    -- rest (#157). Applied to every device already connected and to each one
    -- added later, and reapplied on reload.
    --
    -- Device settings require libinput on the hardware backend. Shortcut
    -- policy applies on both hardware and nested backends.
    input = {
        -- Focused games, VMs and remote desktops can ask for every shortcut.
        -- false refuses them; "fullscreen" allows them only while fullscreen.
        -- Deny names match app_id (Wayland) or WM_CLASS (X11): exact, "*",
        -- or a prefix ending in "*". Reclaim lasts until focus leaves.
        shortcuts_inhibit = {
            allow = true,
            escape = "super+Escape",
            apps = { deny = {} },
        },
        -- Defaults by device type. A touchpad is `Pointer` capability plus
        -- `Gesture` -- the one libinput reports only for a driver that
        -- recognises multi-finger gestures, which in practice means
        -- touchpads and nothing else -- and a plain mouse is `Pointer`
        -- without it.
        touchpad = {
            -- Tapping the pad clicks. libinput leaves this off by default,
            -- which is why a bare compositor's touchpad does nothing to a
            -- tap -- #157's whole opening complaint.
            tap = true,
            -- Scroll direction follows the content under your fingers,
            -- rather than the surface. What every other touchpad on the
            -- market does.
            --
            -- This used to come from SOLIUM_FORM_FACTOR, guessing "a laptop
            -- has a touchpad" for every device at once. A device's own type
            -- answers the real question directly -- a desktop with a USB
            -- touchpad now gets this too, which the guess never could.
            natural_scroll = true,
        },
        -- A mouse keeps libinput's own defaults: no tap (it has no pad to
        -- tap), no natural scroll (a wheel is not a surface).
        mouse = {},
        keyboard = {},
        touchscreen = {
            -- Bind absolute positions to this monitor's connector name.
            -- Unset, use libinput's udev WL_OUTPUT binding; if neither names
            -- a connected monitor, use the first screen. Removing an override
            -- on reload restores that device binding. Relative devices such
            -- as mice and touchpads ignore output.
            -- output = "eDP-1",

            -- How far back, in milliseconds, each finger's velocity (the
            -- `vx` and `vy` of `sol.on("touch")`) is fitted: shorter follows
            -- a change of direction sooner, longer smooths a noisy screen.
            -- A whole number from 1 to 1000; 80 when unset.
            -- velocity_window_ms = 80,
        },
        tablet_tool = {
            -- Same connector binding and fallback as touchscreen.output.
            -- output = "DP-2",
        },
        tablet_pad = {},
        switch = {},

        -- Per-device overrides, matched by name (a case-insensitive
        -- substring of what `libinput list-devices` or `dmesg` calls it) or
        -- by `vendor`/`product` (the same tool's "Vendor"/"Product", or
        -- `lsusb`'s). At least one of the three is required -- an override
        -- naming none of them matches nothing, on purpose, rather than
        -- reaching every device on the machine.
        --
        -- Entries apply in order, over the type default above and over each
        -- other: a later one changes only the fields it names, so two
        -- overrides for the same device can each own a different setting.
        --
        --     devices = {
        --         -- A touchpad that should not act like one.
        --         { name = "SynPS/2 Synaptics", tap = false, natural_scroll = false },
        --         -- A mouse, by its usb id, slowed down.
        --         { vendor = 0x046d, product = 0xc52b, accel_speed = -0.3 },
        --         -- One touchscreen panel, overriding its type's output.
        --         { name = "ELAN Touchscreen", output = "eDP-1" },
        --     },
        devices = {},
    },

    -- Locking. `loginctl lock-session`, a power menu that locks that way, and
    -- a lid switch logind handles itself all send logind's `Lock`; that,
    -- sleep, `idle.lock_after`, `super+ctrl+l` and `sol.lock_now()` all lock
    -- the session the one way this section says: with Solium's own lock
    -- screen, unless `command` names a locker of your own.
    lock = {
        -- A locker of your own, run instead of Solium's lock screen: nothing
        -- by default. Split on whitespace, with no quoting, like an
        -- autostart Exec= line; it runs as a client of this compositor, the
        -- same as any other lock screen.
        --
        --     command = "swaylock -f",
        command = nil,

        -- Hold sleep until the lock is on every screen, Solium's own or the
        -- locker's, or logind's own InhibitDelayMaxUSec (five seconds) runs
        -- out first -- so the machine never wakes showing the desktop it was
        -- left on.
        -- `swayidle`'s own `before-sleep` keeps working either way; set this
        -- to false only to stop the two overlapping.
        before_sleep = true,

        -- Whether `loginctl unlock-session`, from another console or over
        -- SSH, ends Solium's own lock screen: the way out when the password
        -- cannot be checked. false leaves only the password, for a machine
        -- where whoever can reach logind should not unlock this session.
        logind_unlock = true,

        -- Solium's own lock screen (#281): how it takes and checks a
        -- password. The password goes to `solium-auth`, a small helper that
        -- runs PAM's `solium` service; PAM's own rules (pam_faillock) hold
        -- as well as these.
        --
        -- After `attempts` wrong passwords in a row the field is shut for
        -- `seconds`, then twice as long after each further run of them, up
        -- to `max_seconds`.
        lockout = { attempts = 3, seconds = 30, max_seconds = 300 },

        -- Which keyboard layout a password is typed in. "first": the first
        -- layout that types Latin letters, switched to as the session locks
        -- and switched back from as it unlocks, so with `us,ru` a password
        -- is not typed in Cyrillic because Russian was live. "current":
        -- whatever layout is live.
        secret_layout = "first",

        -- How long the helper has to answer before it is stopped and the
        -- password counts as not checked, in milliseconds. A network login
        -- (sssd, LDAP) can take seconds; pam_unix takes a fraction of one.
        helper_timeout_ms = 30000,

        -- When the helper could not answer this time (it crashed, or took
        -- longer than `helper_timeout_ms`), the password typed is tried
        -- again after `seconds`, then twice as long each time, up to
        -- `max_seconds`, at most `attempts` times, until it answers or
        -- Escape clears the field; then it is wiped and can be typed again.
        -- When it never can (it is missing, or PAM has no `solium`
        -- service), the password is wiped at once. When PAM had the password
        -- and asked for more than it (a one-time code), that counts as a
        -- wrong password, toward `lockout`.
        retry = { seconds = 2, max_seconds = 60, attempts = 5 },

        -- The passcode pad a lock screen can show (`SecretKeypad`), for a
        -- touchscreen: "digits", a phone's pad; "letters", the same with
        -- the phone letters under the digits; or "keyboard", the digits and
        -- the letters a-z.
        keypad = "digits",

        -- A PIN, for unlocking with a few digits instead of the password.
        -- There is none until you set one, from a terminal:
        --
        --     solium pin set      (asks for your password, then the PIN twice)
        --     solium pin clear    (asks for your password)
        --
        -- Only an argon2id hash of it is stored, in
        -- ~/.local/state/solium/pin. While a PIN is set, the lock screen asks
        -- for it (`Lock.mode` reads "pin") and the password still works:
        -- whatever is typed that is not `min_length` to `max_length` digits
        -- is checked as the password. The password is needed instead, with
        -- the reason on the lock screen:
        --
        --   * after `attempts` wrong PINs in a row, until it is entered;
        --   * the first time the lock is unlocked after the computer starts;
        --   * when it has not unlocked the lock for `password_after_hours`.
        --
        -- `attempts` is at most 10 and `password_after_hours` at most 72;
        -- more is taken as that. `enabled = false` keeps a PIN that is set
        -- from being used.
        pin = {
            enabled = true,
            min_length = 4,
            max_length = 8,
            attempts = 5,
            password_after_hours = 48,
        },

        -- Whether Solium's own lock screen is the one used. Unset, it is,
        -- unless `command` above names a locker. While it is, each monitor's
        -- lock screen is built as the session starts, and kept, so the
        -- first locked frame is already it; it costs nothing while you work.
        native = nil,

        -- The lock screen itself: a QML file, by path ("~/my-lock.qml"), or
        -- by name, looked for as `qml/lock/<name>.qml` in your
        -- ~/.config/solium/qml/ and then in Solium's. "Lock" is the one
        -- Solium ships. A scene that is missing, will not load, or fails
        -- while it runs is replaced by the shipped one, and that by a
        -- compiled-in fallback, never by the desktop; the log says why.
        -- See docs/ricing.md, "Your own lock screen".
        scene = "Lock",

        -- Which monitor shows the password field: "pointer", the one the
        -- pointer is on; "primary"; or a monitor's name, like "DP-2" (the
        -- primary one while it is not plugged in). The others show their
        -- lock screen without it. Typing goes into the password wherever
        -- it is shown.
        prompt_on = "pointer",

        -- How long the lock screen takes to come down over the desktop as
        -- the session locks (`Lock.state` reads "locking"), in
        -- milliseconds; 0 shows it at once. The keyboard and the pointer
        -- are the lock's from the first instant, but the desktop is still
        -- on screen under it until this is up, so this is at most 600. The
        -- lock taken before sleep never comes down: it is up at once.
        enter_ms = 350,

        -- How long the lock screen stays over the desktop after it unlocks,
        -- playing its exit (`Lock.state` reads "unlocking"), in
        -- milliseconds, counted from the first frame drawn after the unlock;
        -- 0 removes it at once. The desktop has the keyboard and the pointer
        -- from the unlock on, so this is at most 900.
        exit_ms = 450,

        -- How near a passcode pad (`SecretKeypad`), in pixels, the pointer's
        -- movement is kept from the lock screen, as it is over the pad: the
        -- way the pointer takes to a key says which key. 0 hides it only over
        -- the pad itself.
        keypad_margin = 32,

        -- Whether a passcode pad's key is told while a finger or the pointer
        -- holds it: its delegate's `held` property, so the key can answer
        -- its own press. Off, the scene is told only that some key was
        -- pressed, never which, and so can never learn a PIN typed on the
        -- pad; on, it can. A lock screen you trust asks for it.
        keypad_held = false,
    },

    -- X11 windows that are refused a tile, decoration or bar entry outright
    -- (#221): some autostart entries, such as KDE's screen-sharing fallback
    -- `xwaylandvideobridge`, exist only so a portal has something to talk to
    -- and were never meant to be seen. See docs/ricing.md.
    x11 = {
        -- WM_CLASS names to hide, matched case-insensitively against either
        -- field X11 clients set (`xprop WM_CLASS` on a nested window shows
        -- both: class first, instance second). A name here replaces this
        -- whole list rather than adding to it, so keep `xwaylandvideobridge`
        -- in your own copy unless you want it shown again.
        --
        --     hidden = { "xwaylandvideobridge", "my-tray-helper" },
        hidden = { "xwaylandvideobridge" },
    },

    -- The windows, for a shell that is its own program (#50): a dock, a task
    -- switcher or a panel's window list over wlr-layer-shell. Every window a
    -- script is told of is listed, with its title, application, monitor and
    -- state, and nothing else (no menus, no window still loading).
    --
    --   list     ext-foreign-toplevel-list-v1: each window's title and
    --            application, and when it goes. Read-only.
    --   manage   wlr-foreign-toplevel-management-v1: the same with the
    --            monitor and the states, and requests to focus, close,
    --            minimize, maximize and fullscreen a window. Each request
    --            reaches Lua as an action of the `windows` vocabulary from
    --            the surface "foreign-toplevel" -- what the shipped taskbar
    --            sends -- so `actions.lua` and its overrides answer it. Where
    --            a dock shows a window is that window's `icon` in
    --            `sol.windows()`.
    --
    --   capture  what a screen share of one window is a picture of, through
    --            ext-image-copy-capture-v1, naming the window by its handle
    --            on `list` (so it needs `list`):
    --              "client"  the window as its application drew it, its
    --                        menus over it, the same whatever frame it has
    --              "pane"    the window as it is on screen: its frame, its
    --                        shadow's room and the effects drawn on it
    --              false     no window can be captured; monitors still can
    --            Either way it is the window alone, at its monitor's scale,
    --            whatever covers it and wherever it is: a minimised window
    --            or one on another workspace is captured too, and is told to
    --            keep drawing while it is.
    --
    -- Every client is offered both lists: `false` takes one away from them
    -- all, closing what it handed out. Neither is needed by Solium's own
    -- shell.
    toplevels = { list = true, manage = true, capture = "client" },

    -- The monitors, for a program that arranges them (#51): kanshi's
    -- profiles, wlr-randr, a settings panel, over wlr-output-management-v1.
    -- Every connected monitor is listed with the modes it offers and how it is
    -- driven now, one switched off by `monitors` below too, so a program can
    -- turn it on. What a program proposes is read whole -- each mode one its
    -- monitor offers, each scale between 0.5 and 8, at least one monitor on --
    -- and then reaches Lua as the action `monitors.apply` from the surface
    -- "output-management", which the shipped `output_management.lua` answers
    -- with `sol.monitors`, keeping `primary`, HDR and bit depth from
    -- `monitors`, which a program has no word for. A new mode, rotation or
    -- vrr lights that monitor again, as plugging it in does. It
    -- lasts until the configuration is read again, which starts from
    -- `monitors`. `false` offers it to no program.
    output_management = true,

    -- Shells that are their own programs, through wlr-layer-shell: bars,
    -- docks, desktops and wallpapers drawn by a client rather than by a
    -- scene of Solium's (#461).
    layer_shell = {
        -- Which of their surfaces below the windows, on the bottom and
        -- background layers, take the pointer and touch. `true` is every
        -- one: a desktop of icons, a widget layer or a dock there is
        -- clicked like any other surface. `false` is none: each is passed
        -- through, so a press reaches what is under it -- a scene of yours
        -- on a lower layer, or the desktop. A list takes only the surfaces
        -- whose namespace it names, each exact, `*`, or a prefix ending in
        -- `*`; `WAYLAND_DEBUG=1` on the client shows the namespace it asks
        -- for in `get_layer_surface`.
        --
        --     input_below = { "lunaria-desktop", "dock*" },
        --
        -- Surfaces above the windows always take input.
        input_below = true,
    },

    -- Who takes the keyboard on a click or a hover, and when nobody does
    -- (#219). `lua/modes.lua` hands this over on every mode change, so a
    -- mode's own entry below answers immediately, without waiting for a
    -- reload.
    focus = {
        -- A press on empty desktop, the wallpaper, or a shell surface that
        -- does not take the keyboard clears keyboard focus, so a window you
        -- clicked away from stops taking what you type. `false` leaves the
        -- last focused window holding the keyboard until something else
        -- takes it.
        clear_on_empty_click = true,

        -- How long after a key or a press in an application, in milliseconds,
        -- it may still bring a window forward for it: the browser answering a
        -- link clicked in a chat (#136). An application asking later, or with
        -- nothing of yours behind it, or once you have pressed something in
        -- another, leaves the keyboard where it is, and its window is marked
        -- `urgent` instead. `0` is never, and a notification or a tray item you
        -- click still brings its window forward. A new window is not asked about: it
        -- takes the keyboard as it opens, unless a rule says `focus = false`
        -- (`windows.rules`).
        -- `a_token_a_client_mints_itself_does_not_take_the_keyboard`,
        -- `a_serial_too_old_for_activation_timeout_does_not_take_the_keyboard`.
        activation_timeout = 10000,

        -- Per mode (the names `modes.register` uses): `"click"` focuses a
        -- window only on a press; `"follow"` also focuses it when the
        -- pointer moves over it. Applied the moment the mode changes, and
        -- never carried over from the mode you switched from. Who decides,
        -- highest first (#128):
        --
        --   1. an entry of yours here, for the mode;
        --   2. your own `follow` below, for every mode at once;
        --   3. the entries shipped here;
        --   4. the machine's own answer
        --      ([#159](https://github.com/Lilium-Linux/solium/issues/159),
        --      `SOLIUM_FORM_FACTOR`): follow on a desktop or a laptop, not
        --      on a tablet or a phone.
        --
        -- Shipped, tiling and scrolling follow the pointer, which is what
        -- every tiling compositor people arrive from does: their windows
        -- never overlap, so pointing at one is choosing it. A shipped
        -- "follow" is the machine's own answer, though, so a tablet or a
        -- phone, with no pointer to hover, stays click-only in them; an
        -- entry of yours follows on any machine. Floating -- the desktop,
        -- with no layout in charge and windows free to overlap -- is
        -- click-only: a window you are not using sits under the pointer on
        -- the way to the one you want, and hovering it should not steal the
        -- keyboard from what you were typing into.
        --
        --     focus = { modes = { floating = "follow", scrolling = "click" } },
        --
        -- An entry that is neither word counts as none.
        -- `your_mode_entry_then_your_focus_follow_then_the_shipped_entry_then_the_machine`,
        -- `the_shipped_focus_follows_the_pointer_in_tiling_and_scrolling_and_not_in_floating`,
        -- `on_a_tablet_the_shipped_layouts_leave_hover_to_the_machine` and
        -- `the_shipped_modes_each_hand_over_their_own_focus_model`.
        modes = {
            floating = "click",
            tiling = "follow",
            scrolling = "follow",
        },

        -- Where the keyboard goes when the window that has it closes (#128):
        -- per mode, a list of these, tried in order until one finds a window
        -- on screen. The keyboard moves when the close lands -- as the window
        -- finishes fading, not while you can still see it -- and when a
        -- window goes on its own.
        --
        --   "pointer"    the window under the pointer, where the windows are
        --                going: what hovering would pick the moment the
        --                pointer moved, so it comes first where hover focus
        --                is on.
        --   "neighbour"  the window that takes its place on its monitor --
        --                the tile that grows into the space, the column that
        --                slides into it -- or, where nothing does, the one
        --                nearest to where it stood. Of several, the one you
        --                used last.
        --   "recent"     the window you used before it, still open on its
        --                monitor.
        --   "topmost"    the topmost window on screen, on any monitor: what
        --                the compositor does with no configuration, after
        --                the window under the pointer.
        --
        -- A word that is not one of these is named in the log and skipped.
        -- An empty list, `{}`, leaves the keyboard on nothing until you
        -- click or point at a window. A mode with no entry here gets the
        -- compositor's own rule, `{ "pointer", "topmost" }`.
        --
        --     focus = { after_close = { tiling = { "recent", "topmost" } } },
        --
        -- `in_tiling_the_window_that_takes_the_space_takes_the_keyboard`,
        -- `in_scrolling_the_column_that_takes_the_place_takes_the_keyboard`,
        -- `in_floating_the_window_focused_before_it_on_that_monitor_takes_the_keyboard`,
        -- `with_after_close_pointer_the_window_under_the_pointer_takes_the_keyboard`
        -- and `with_after_close_recent_tiling_hands_the_keyboard_to_the_window_used_before`.
        after_close = {
            floating = { "recent", "topmost" },
            tiling = { "pointer", "neighbour", "topmost" },
            scrolling = { "pointer", "neighbour", "topmost" },
        },

        -- `click` and `follow` above, for every mode at once rather than one
        -- at a time -- not here by default, so that leaving them out means
        -- the shipped entries in `modes` and then this machine's own answer,
        -- rather than a fixed default that cannot know it. Yours outrank
        -- every shipped entry, and an entry of yours in `modes` outranks
        -- your `follow`; `click` has no entries per mode, so it is yours or
        -- the machine's:
        --
        --     focus = { follow = false },   -- never follow the pointer, in any mode
        --     focus = { follow = false, modes = { tiling = "follow" } },   -- only in tiling
        --     focus = { click = false },    -- a mode must `sol.focus` its own clicks
        --
        -- `your_focus_follow_false_keeps_every_mode_from_following_unless_you_name_one`.

        -- Where the pointer goes when the keyboard moves (#220).
        --
        -- Moving focus with the keys -- `super+arrows`, a workspace key, a
        -- move -- would leave the pointer over the window you left. With this
        -- it goes to the window that took the keyboard, and its picture
        -- glides there along `motion`. The pointer itself is there at once,
        -- so what it is over -- a hover, a click, the cursor's shape -- is
        -- the new window's from the first instant. Moving the mouse while it
        -- glides carries on as `interrupt` says, and a click that takes the
        -- pointer along waits for the button to come up, so the click lands
        -- where it was aimed. `lua/follow.lua` is the whole of the policy,
        -- and `sol.warp` the compositor's part.
        cursor = {
            -- Which focus changes take the pointer along, by what moved the
            -- keyboard: the `source` the `focus` event is told
            -- (docs/modes.md). The keys do and the mouse does not: a click
            -- or a bar's window chip is a hand already on the pointer, and a
            -- window that opens is not somewhere you went.
            follows = {
                binding = true, -- any key binding: a workspace key, the overview's keys
                direction = true, -- super+arrows and super+h/j/k/l
                move = true, -- super+shift+arrows, scrolling's column moves: to where the window was moved
                click = false, -- a press on a window, or on one in the overview
                scroll = false, -- the wheel with super held
                drop = false, -- a dragged window let go
                touch = false, -- a touch on a window
                hover = false, -- focus following the mouse
                surface = false, -- a bar's window chip, the dock, a shell's search
                open = false, -- a window opening
                activate = false, -- an application bringing its window forward
                settle = false, -- the window you were in went, and another took over (focus.after_close)
                script = false, -- `sol.focus` from anything else
            },
            -- Where on the window: "center", or a share of its width and
            -- height, as `{ x = 0.5, y = 0.25 }`.
            to = "center",
            -- How the picture travels there: milliseconds and an easing, as
            -- every `motion` here, or `easing = "spring"`, which takes as
            -- long as it takes. `false` puts it there at once.
            motion = { duration = 260, easing = "outCubic" },
            -- Where the mouse carries on from if it moves before the picture
            -- lands: "pointer", from where the pointer already is -- the
            -- picture jumps there, and with focus following the mouse the
            -- window the key chose keeps the keyboard -- or "picture", from
            -- where you see the picture, which may be over the window you
            -- left.
            interrupt = "pointer",
            -- A key that focuses again the window that already has the
            -- keyboard -- scrolling does after every key it binds, `super+r`
            -- that only widens the column included -- takes the pointer to
            -- it too when true. The keys that move the focused window take
            -- it along by `follows.move` either way.
            refocus = false,
            -- A workspace switch that leaves no window to take the keyboard,
            -- from a source above that takes the pointer along: "center" puts
            -- the pointer in the middle of the monitor that switched, "stay"
            -- leaves it where it is.
            empty_workspace = "center",
        },
    },

    -- Telling the rest of the session that Solium is its desktop.
    --
    -- Portals, programs D-Bus starts on demand, ~/.config/autostart and user
    -- services written for "a graphical session" are all started by systemd
    -- or by D-Bus, and they find the display only if they are told where it
    -- is. Read when the session starts, so a reload does not change it.
    -- `systemd` and `autostart` count only when Solium is started as the
    -- session: the session file's `solium-session`, which runs
    -- `solium --tty --session`. `solium --tty` by hand and a nested run leave
    -- the session around them alone, unless SOLIUM_SESSION_BUS names a bus to
    -- tell instead. `stop_timeout` counts however Solium was started. The
    -- tests are in `session.rs`: `a_reload_leaves_the_session_as_it_began`,
    -- `a_manual_tty_start_tells_nobody`,
    -- `a_nested_run_tells_nobody_unless_it_is_given_a_bus`,
    -- `the_target_is_stopped_and_the_variables_unset_on_exit`,
    -- `session_systemd_false_tells_nobody_anything` and
    -- `session_autostart_false_starts_the_session_without_autostart`.
    session = {
        -- Tell systemd's user manager and D-Bus activation WAYLAND_DISPLAY,
        -- DISPLAY, XDG_CURRENT_DESKTOP and XDG_SESSION_TYPE, and start
        -- solium-session.target, which starts graphical-session.target and
        -- every unit you have attached to it. On exit the target, and
        -- graphical-session.target with it, is stopped and the variables
        -- unset. `false` does none of it.
        systemd = true,
        -- Whether solium-autostart.target starts beside it: XDG autostart,
        -- the programs in ~/.config/autostart and /etc/xdg/autostart, which
        -- is how a polkit agent, a keyring or nm-applet usually start.
        -- `false` leaves autostart out, and solium-session.target, with
        -- whatever is attached to it, still starts.
        autostart = true,
        -- How long, in milliseconds, SIGTERM, SIGINT or SIGHUP waits for
        -- Solium to stop cleanly, however it was started. The first of them
        -- stops it the way a quit binding does. If it is still running this
        -- long afterwards, something inside it has stopped answering, and
        -- it ends at once. The same signal again, half a second or more
        -- after the first, ends it at once too. Tests in `signals.rs`:
        -- `a_process_that_cannot_stop_ends_when_its_stop_timeout_has_passed`,
        -- `the_same_signal_twice_ends_a_process_that_cannot_stop` and
        -- `the_same_signal_twice_at_once_is_one_request`.
        stop_timeout = 5000,
        -- The graphics card that runs the desktop, in a machine with several:
        -- its device ("/dev/dri/card1", or one of the names in
        -- /dev/dri/by-path, which stay the same) or its driver ("nvidia").
        -- Left out, the one the machine started on. Monitors in another card
        -- stay dark; `solium --probe` lists the cards and what is in them.
        -- gpu = "amdgpu",
    },

    -- How every window is framed.
    --
    -- A style is a **folder** under `qml/panes` holding a `Pane.qml`: what the
    -- frame reserves from the client, and a list of layers, each its own QML
    -- scene at its own depth -- behind the client, in the frame, or above it.
    -- A name is one of the folders below, or one of your own in
    -- ~/.config/solium/qml/panes, which shadows a shipped one of the same
    -- name. A path is anywhere.
    --
    --   "glass"      the default: the window and its bar one rounded piece of
    --                dark liquid glass, the bar along the bottom with the
    --                buttons at its left, the title after them and the
    --                application's icon at its right; a thin dark shade just
    --                inside the window's rounded edge while it does not have
    --                the keyboard
    --   "top"        a titlebar above the window, opaque and square: the
    --                default until glass, and `pane = "top"` in user.lua
    --                goes back to it
    --   "left"       a titlebar down the left side
    --   "bottom"     a titlebar underneath
    --   "border"     no bar, just a frame
    --   "reactive"   a border lit where the cursor is, with a bar
    --   "proximity"  a border that answers the pointer arriving and leaving
    --   "reveal"     a bar that slides out of the window's edge on approach
    --   "pulse"      a bar with an animation running in it
    --   "rounded"    the window's own corners cut round, with a bar that
    --                fills the two notches at the top
    --   "flush"      a window with a square top and a rounded bar sitting
    --                flush on it
    --   "shadow"     a drop shadow behind the window, from stacked
    --                rectangles rather than a blur
    --   "none"       no frame at all: no bar, no border, and no QML scene
    --                built per window. For a desktop with no window furniture,
    --                or a tiling layout whose own bar makes a titlebar
    --                redundant.
    --
    -- "glass", "rounded" and "flush" cut the client's corners as it is
    -- drawn, at no extra cost: no pass and no copy of the window. The panes
    -- README, `qml/panes/README.md`, has what each style is made of and
    -- costs. A style folder may also give its windows effect rules, in an
    -- `effects.toml` beside its Pane.qml; yours in `effects.rules` win over
    -- them. "glass" is the one that ships with a rule: the `glass` effect
    -- behind every window it frames, except a fullscreen one, which keeps
    -- direct scanout. Its blur is run once per monitor and shared, and each
    -- window refracts its own share; the other styles cost no effect at all.
    -- SOLIUM_PANE overrides this, for one run.
    --
    -- A single QML file still works and is still called a decoration: drop one
    -- in ~/.config/solium/qml/decorations and name it here. It is one layer in
    -- the frame, which is what every style was before folders.
    --
    -- This setting was called `decoration` when a style was one file. The old
    -- name is still read -- see the bottom of this file.
    pane = "glass",

    -- Who draws a window's frame: Solium, in the `pane` style above, or the
    -- application itself (#462). An application says which it wants through
    -- xdg-decoration, or never says, which by that protocol means it draws
    -- its own: GTK4 and libadwaita applications and Firefox never say, and
    -- draw a headerbar whatever they are told.
    --
    --   "prefer"  the default: Solium's whole frame, its bar included, for an
    --             application that leaves it to Solium or asks for it; for one
    --             that asks to draw its own titlebar or never says, the
    --             style's client-side frame -- its border, shadow, corners and
    --             focus around the application's own headerbar. No window has
    --             two titlebars, and every window looks like one family.
    --   "force"   Solium's whole frame on every window, and an application
    --             asking to draw its own titlebar is told Solium draws it. One
    --             that draws its own anyway has two.
    --   "allow"   the client-side frame unless an application asks for
    --             Solium's whole one.
    --
    -- A rule gives one application, or several, a policy of their own: each
    -- `app_id` exact, `*`, or a prefix ending in `*`, and the last rule that
    -- matches wins. `sol.windows()` lists the ids, and so does `appId` in a
    -- frame.
    --
    --     frames = {
    --         policy = "force",
    --         rules = { { match = { app_id = "org.gnome.*" }, policy = "prefer" } },
    --     },
    --
    -- Applications say which they want through xdg-decoration, and GTK3 ones
    -- (Firefox among them) through KDE's server-decoration protocol, which is
    -- offered beside it. A pane style says what its client-side frame is, in
    -- its `clientSideInsets` and its layers' `clientSide`
    -- (qml/panes/README.md), and an effect rule matches such a window with
    -- `client_side = true`. X11 windows are not asked: they say whether they
    -- want a frame through their Motif hints. A change here reframes the
    -- windows already open.
    frames = {
        policy = "prefer",
        rules = {},
    },

    -- How long, in milliseconds, a frame may spend building the windows'
    -- frames when the pane style changes -- from here, `sol.pane`, or a
    -- configuration that frames tiled and floating windows differently.
    -- Windows keep the frame they have until every new one is built, and then
    -- change together, so the screen goes on moving meanwhile instead of
    -- standing still while every frame is built at once. At least one of a
    -- style's layers is built a frame however small this is; more is a
    -- shorter switch, paid for in the frames it happens in. A window's frame
    -- from the style before is kept, so switching back builds nothing.
    -- `decoration::tests::a_budget_of_nothing_builds_one_scene_a_pass_and_more_builds_more`.
    pane_build = 2,

    -- How one window's frame gives way to another style's: a rule of
    -- `windows.rules` with a `pane`, or `sol.pane(id, "<style>")`. Both are
    -- drawn while it lasts, one fading over the other, and the window's own
    -- content keeps its size and glides to where the new frame puts it.
    -- `duration` is milliseconds, `easing` a curve; false changes at once.
    -- Every window's style changing together (`pane`) is not this.
    -- `state::tests::real_client::reflow_on_close::styles::a_window_changing_style_draws_both_frames_and_never_neither`.
    pane_change = { duration = 200, easing = "outCubic" },

    -- The pane style's own parameters, for every window, whatever the style
    -- reads: `pane_values = { accent = "#8be9fd", thickness = 2 }` is
    -- `values.accent` and `values.thickness` in its QML (`sol.pane_values`).
    -- One window's own are a rule's `values`. Which there are is the style's
    -- to say, so nothing here is checked.
    pane_values = {},

    -- What a window does between being asked for and its application
    -- arriving. A window's life starts when you ask for it, not when the
    -- program gets around to connecting -- these decide what that looks like.
    loading = {
        -- Which QML draws it. A name is one of the scenes in `qml/loading`,
        -- or one of your own in ~/.config/solium/qml/loading, which shadows a
        -- shipped one of the same name. A path is anywhere. SOLIUM_LOADING
        -- overrides this, because that is set per run.
        scene = "window",
        -- How long to keep a window open for an application that never
        -- arrives, in milliseconds. After that the layout is told the window
        -- has gone, and the window fades out of its place with the same fade
        -- a window you close plays, the scene it was showing fading with it.
        -- There is no application to ask, so there is nothing to wait for and
        -- nothing to refuse. A window whose scene would not load has nothing
        -- on screen to fade, and goes at once.
        --
        -- An application that was already running does not arrive either: it
        -- answers the launch by bringing forward the window it has, and the
        -- window opened for the launch goes the same way the moment it does,
        -- without waiting this long. The view goes to the window it brought
        -- forward, on its own workspace (`activate` in docs/modes.md, and
        -- `relaunching_an_application_whose_window_is_on_another_workspace_keeps_it_there_and_brings_it_into_view`).
        --
        -- A splash does not arrive either (#295). A window of the application
        -- that names one size and only one -- Vesktop's 300x350 one, before
        -- its main window -- is shown over the middle of the waiting window at
        -- its own size, and the waiting window goes on waiting for a window
        -- that can fill it. When the splash goes, this starts again. One still
        -- there when this runs out was the application's window after all,
        -- and becomes an ordinary one as the waiting window goes. (Bringing
        -- the launch's activation token proves nothing: Vesktop's splash
        -- brings it.)
        patience = 8000,
        -- Whether it takes its place in the layout straight away. With this
        -- off, the other windows only move aside once the application is
        -- really there -- less eager, and some people will prefer it.
        reserves_a_slot = true,
        -- Whether the frame is *drawn* while it waits. The room it takes is
        -- reserved either way, so the window does not change shape when the
        -- application arrives; this only decides whether the bar is on screen
        -- meanwhile. On, and you get a close button for an application that is
        -- not coming. Off, and the scene has the whole window.
        decorated = false,
        -- How long the scene takes to fade off the application that replaced
        -- it, in milliseconds. It is drawn *over* the window, so what is
        -- underneath is already the application. 0 cuts straight to it.
        fade = 180,
    },

    -- Closing a window: the frame's button, `sol.close`, super+q.
    close = {
        -- How long an application has to answer before its window fades
        -- anyway, in milliseconds. The application is asked first, and the
        -- window stays as it is meanwhile:
        --   * it goes -- the window fades from that moment, which for an
        --     application that simply closes is the next frame or two;
        --   * it asks inside its own window, as a terminal does with "are
        --     you sure?" -- the window never fades at all, and stays where
        --     it is with the question in it;
        --   * it says nothing for this long -- the window fades as if it had
        --     gone, and comes back a second later if it is still there.
        -- 0 fades every window the moment you close it, and brings back the
        -- ones that refuse, which is how every close behaved before #231.
        -- X11 windows cannot say they have read the request, and always fade
        -- at once.
        -- `a_window_whose_application_asks_inside_it_is_never_faded`,
        -- `a_window_whose_application_goes_fades_as_soon_as_it_has_gone` and
        -- `a_window_whose_application_says_nothing_fades_when_the_patience_runs_out`.
        patience = 100,
    },

    -- Reload automatically when a file this configuration loaded changes
    -- (#223): the configuration directory itself, every Lua module
    -- `require` found in it, your pane styles, your loading scenes and your
    -- shell, if you have one. Saved the same way `super+shift+r` reads it --
    -- a broken file leaves the running configuration alone and reports it
    -- the same way a manual reload does.
    reload = {
        -- false turns this off entirely: nothing is watched at all, not
        -- merely "watched but never acted on" -- so a configuration directory
        -- on a slow network mount, say, costs nothing once this is off.
        automatic = true,

        -- How long a burst of writes waits to go quiet before the one reload
        -- it earns, in milliseconds. An editor that saves by writing a
        -- temporary file and renaming it over the original fires this
        -- several times a few milliseconds apart; 300 lands all of them in
        -- one quiet period while still feeling instant for a single save.
        quiet_ms = 300,
    },

    -- What a window looks like while it is changing size: while you drag
    -- its edge or a seam, while a layout glides it to a new tile, and while
    -- it glides into or out of fullscreen or maximised.
    --
    -- A client cannot be resized; it can only be *asked*, and it answers when
    -- it gets round to it -- a few milliseconds for a terminal, rather more
    -- for a browser. The compositor does not wait for that answer: the
    -- rectangle you are dragging, or the glide has reached, is what it draws,
    -- from the first frame, and the client's picture -- the old one, or its
    -- answer while the glide is still on its way -- goes into it until the
    -- two agree. This decides how, which is entirely taste.
    resize = {
        -- "crop", the default: the picture at its own size, never scaled,
        -- from the window's top-left corner whichever edge moves, as
        -- Hyprland draws it. What is larger than the window is cut off along
        -- the right or the bottom, and what it does not cover is `background`
        -- below. So the window beside a dragged seam keeps its picture
        -- against the seam as it moves, and the left of a left-aligned page,
        -- a prompt or a gutter, moves with a left edge you drag.
        --
        -- "anchor": the same, against the edges that are not moving instead
        -- -- the right edge of a window you shrink from the left, the
        -- top-left when every edge moves. A window's contents stay still
        -- while one side of it moves, and a gap or a cut opens along the
        -- edge that does: at a seam, between the two windows.
        --
        -- "stretch": the picture scaled to fill the window, each way on its
        -- own. Nothing is ever uncovered, but text is drawn wider or taller
        -- than the application drew it until it catches up -- nearly twice
        -- as wide on a glide that halves a terminal. What most compositors
        -- do, and what Solium did before #233.
        --
        -- "scene" draws the window's QML scene over it -- the same one a
        -- window wears before its application has painted. Today that only
        -- reaches a window resized before its application ever arrived;
        -- anywhere else it behaves as "anchor".
        --
        -- Whatever this says, a client that *refuses* the size it is offered
        -- -- Firefox will not go under its minimum width -- is never
        -- stretched once it has said so, and the window takes the size the
        -- client chose when you let go of the edge. Anything else is named in
        -- the log and the default kept.
        fill = "crop",

        -- What shows in the part of a window its picture does not cover
        -- under "anchor", "crop" or "scene". "edge", the default, stretches
        -- the picture's own edge over it -- its last column beside it, its
        -- last row under it -- so a window whose application is behind looks
        -- like it has more of its own background, and a transparent one
        -- stays transparent, as Hyprland does it. "#rrggbb", or "#rrggbbaa"
        -- with an alpha, fills it with a colour instead (the theme's darkest
        -- grey, "#1c1c1c", was the default before). "none" draws nothing
        -- there, so what is behind the window -- or a style's own `behind`
        -- layer -- shows. Anything else is named in the log and the default
        -- kept.
        background = "edge",

        -- How long, in milliseconds, a window waits at the rectangle a
        -- change gave it for its application to draw at that size, once the
        -- change is over: after you let go of an edge, after a fullscreen or
        -- maximise glide lands, and after a layout puts a window in a tile,
        -- at once or by a glide -- when its picture also stays against the
        -- edges the glide did not move. Then the window is shown at the size
        -- the application has. 0 (do not wait) to 5000; anything else is
        -- named in the log and the default kept.
        -- `a_longer_patience_keeps_a_landed_glides_picture_where_it_was_for_longer`.
        patience = 250,

        -- How often, at most, the application is told its new size while you
        -- drag an edge, in times a second. 0, the default, tells it on every
        -- frame the drag moves -- as often as your monitor refreshes -- so
        -- its picture is never more than its own drawing time behind the
        -- edge. Whatever this says, an application still drawing the last
        -- size it was told hears the next once it has drawn it (or after a
        -- tenth of a second of silence), so one slower than your monitor
        -- draws the newest size each time rather than drowning in them. A
        -- number caps it: 10 was the fixed rate before. 1 to 1000; anything
        -- else is named in the log and the default kept.
        -- `a_drag_tells_its_client_on_every_frame_unless_capped`.
        tell_hz = 0,

        -- What a window is drawn at while you drag its edge. "app", the
        -- default, draws it at the size its application has drawn, against
        -- the edges you are not moving: its frame always wraps its content,
        -- with no gap and nothing cut off, and the edge is a frame or so
        -- behind the pointer -- as KWin does. "pointer" draws it exactly where
        -- the pointer is, and `fill` above decides what covers the difference
        -- until the application catches up -- as Hyprland does. A floating
        -- window only: the windows a tiled drag moves share their edges, so
        -- they follow the pointer, or move in rounds as `sync` below says.
        -- Anything else is named in the log and the default kept.
        -- `a_dragged_window_follows_its_application_unless_told_otherwise`.
        follow = "app",

        -- How long, in milliseconds, the windows a layout's drag moves --
        -- the two sides of a tiled seam -- wait for one another's
        -- applications. 0, the default, moves each to the pointer at once,
        -- as Hyprland does, and `fill` and `background` cover what an
        -- application has not drawn yet. A number moves them in rounds
        -- instead: each is told its new size at once, and a window whose
        -- application has drawn it is held at its old place until the others
        -- have too, so every frame shows each window drawn for the seam it is
        -- shown at -- at the slower application's pace, in steps behind the
        -- pointer. The number is the longest one slow application holds the
        -- others up for. 0 to 5000; anything else is named in the log and the
        -- default kept.
        -- `a_seam_moves_once_both_of_its_clients_have_drawn`.
        sync = 0,

        -- Whether a window being resized is told to draw its next size the
        -- moment a frame showing its last one starts to be drawn, rather than
        -- once that frame has reached the screen. Most applications -- Qt and
        -- GTK among them -- draw a new size only when told they may draw, so
        -- with this they draw it while the compositor is still drawing the
        -- last one, instead of one after the other, and a window can follow
        -- its edge on every refresh of a fast monitor. false waits for the
        -- screen, as every other window does. Anything else is named in the
        -- log and the default kept.
        -- `a_window_being_resized_is_told_to_draw_again_when_its_frame_starts`.
        overlap = true,

        -- A fill of its own for a mode (the names `modes.register` uses),
        -- for every size change made while that mode is in charge: its
        -- drags, its glides, and a fullscreen glide begun in it. A mode with
        -- no entry takes `fill` above. Handed over whenever the mode
        -- changes, as `focus.modes` is:
        --
        --     resize = { modes = { scrolling = "stretch" } },
        --
        -- An entry that is not a fill is named in the log and the default
        -- kept, as `fill`'s is.
        -- `each_mode_fits_a_resize_by_its_own_fill_or_the_one_for_every_mode`.
        modes = {},
    },

    -- A fullscreen window: what it covers, and how a window goes fullscreen
    -- and comes back (super+f, or the application asking).
    fullscreen = {
        -- What a fullscreen window covers, when it is the one in front on the
        -- workspace its monitor is showing.
        --
        -- "top", the default: the top layer, so a bar -- a client's, like
        -- Waybar, or one declared with `sol.surface` -- goes under a
        -- fullscreen video or game, and the video takes the clicks where the
        -- bar was. The overlay layer stays over it: notifications, an OSD, a
        -- launcher. A window going fullscreen goes over the bars as it starts
        -- to grow, and one leaving goes back under them once it has finished
        -- shrinking.
        --
        -- "none": nothing, and the bars stay over fullscreen windows.
        --
        -- Anything else is named in the log, and the default kept.
        covers = "top",

        -- Once it covers the monitor and has stopped moving, a fullscreen
        -- window has the monitor to itself: no pane style, no effect, no
        -- opacity of a rule's is drawn on it, whatever `effects.rules` says,
        -- and nothing behind it is drawn at all. Its own buffer then goes
        -- straight to the display, which costs nothing and adds no delay.
        -- What is over it still shows -- a notification, a launcher -- and
        -- takes that away only while it is there. An application that lets
        -- what is behind it show through is drawn with it, as ever.
        --
        -- `false` draws it as any window is drawn, effects and all.
        -- `SOLIUM_PACING=1` says of every slow frame whether its monitor got
        -- a window's own buffer, and if not, what was in the way.
        scanout = true,

        -- Whether such a window may tear when it asks to: a game with vsync
        -- off says so, and its frame is then shown the moment it is finished,
        -- part of the way down the screen, rather than at the display's next
        -- refresh. Only on a driver that can, and only while nothing is over
        -- the window, its pointer included; the rest of the time it waits for
        -- the refresh, and so does a game that never asked.
        tearing = true,

        -- What one application gets instead. A rule names windows by `app_id`
        -- (the whole name, or a prefix ending in *), by `content_type` (what
        -- the application says it shows: "game", "video", "photo" or
        -- "none"), or both, and says any of `scanout`, `tearing` and `vrr`
        -- -- whether a monitor whose `vrr` is "fullscreen" follows it. Of two
        -- that match and say the same thing, the later one wins:
        --
        --     fullscreen = {
        --         rules = {
        --             { content_type = "video", vrr = false },
        --             { app_id = "steam_app_730", tearing = false },
        --         },
        --     },
        rules = {},

        -- How a window grows to cover its monitor, and shrinks back to where
        -- it was: from wherever it is drawn, as a window a layout moves
        -- glides, so pressing the key again half way turns it round where it
        -- is. The application is told its new size the moment the key is
        -- pressed, and its last picture goes into the new rectangle as
        -- `resize.fill` above says until it has drawn one at that size:
        -- through the glide and after it, for a quarter of a second past the
        -- landing at most, and then the window is shown at the size the
        -- application has. Once it has answered the window is drawn as it
        -- is, with nothing in between, so a game or a video can be shown
        -- directly.
        --
        -- `duration` is in milliseconds and `easing` is a curve, by name or
        -- as four numbers, as for every `motion` here (docs/animation.md).
        -- `false` makes every change instant -- nothing is moved or held,
        -- and the window is drawn as it is on the next frame --
        -- and `true` is the motion below again:
        --
        --     fullscreen = { animate = false },
        --
        -- Change this default and `SHIPPED` in `lua/fullscreen.lua` with it:
        -- that is the motion `animate = true` turns back on.
        animate = { duration = 260, easing = "outCubic" },

        -- Applications that go fullscreen and back at once whatever `animate`
        -- says, by their app id: the name `app_id` gives each window in
        -- `sol.windows()`. A game, or a video player started fullscreen, may
        -- want to be there at once:
        --
        --     fullscreen = { instant = { app_id = { "mpv", "gamescope" } } },
        --
        -- Empty as shipped, so every application animates. A list is
        -- replaced whole, so the list you write is the whole list.
        instant = { app_id = {} },
    },

    -- How a window is maximised to fill the work area of its monitor, and
    -- restored (super+shift+m, or the button on its frame). The same two
    -- settings as `fullscreen`'s and read the same way, but on their own: a
    -- maximise can move differently from a fullscreen, or not at all, and
    -- changing one changes nothing about the other.
    maximize = {
        -- How a window grows to fill the work area and shrinks back, as
        -- `fullscreen.animate` says for going fullscreen: a duration and an
        -- easing, `false` for instant, or `true` for the motion below.
        --
        --     maximize = { animate = false },
        --
        -- Change this default and `SHIPPED` in `lua/fullscreen.lua` with it.
        animate = { duration = 220, easing = "outCubic" },

        -- Applications that are maximised and restored at once whatever
        -- `animate` says, by app id, as `fullscreen.instant` lists them.
        instant = { app_id = {} },

        -- A maximised window does not move. Drag it by its titlebar -- or
        -- with the drag modifier, or a finger -- and it stays where it is
        -- until the pointer has gone this many pixels from where you took
        -- hold of it; then it is restored to the size it had before, under
        -- the pointer, held where you took it along its titlebar, and the
        -- drag goes on moving it. It shrinks there with the motion
        -- `animate` above gives a restore. A window maximised out of a
        -- layout's tile comes off at its tile's size, and is let go into a
        -- tile as any tiled window you drag is.
        --
        -- A few pixels, so a click or a double click on the titlebar, which
        -- a hand moves a pixel or two, stays a click. 0 restores it on the
        -- first motion; anything that is not a number of 0 or more is 6.
        -- `lua/floating.lua` does all of this, with `sol.drag_hold` and
        -- `sol.drag_grip`.
        restore_after = 6,
    },

    floating = {
        -- Whether a floating window's edge drag stops at its application's
        -- own minimum and maximum size (#115). The layouts' say in the matter
        -- is `tiling.client_minimum` and `tiling.client_maximum`; this one is
        -- the compositor's, because no layout is asked about a floating drag.
        --
        -- "respect", the default: the frame you drag never shows a size the
        -- application is about to refuse. "ignore": the drag goes wherever
        -- the pointer does, as before #115, and an application that refuses
        -- the size is treated as the end of `resize` above says. An
        -- application in `tiling.client_size_ignore` is not believed here
        -- either. Anything else is read as "respect".
        client_limits = "respect",

        -- Snapping a window like Windows does (#222): `lua/floating.lua`.
        --
        -- Bound only while floating is the mode in charge -- toggled the way
        -- `overview.lua` binds Escape only while it is up -- so tiling and
        -- scrolling keep the plain arrows for focus by direction (#150) and
        -- these never clash with them. `false` unbinds one, as a key in
        -- `bindings` above does; a different combo rebinds it.
        --
        --   left, right   snap the focused window to that half of its
        --                 monitor's work area. Pressed again from that half,
        --                 the next monitor that way, if there is one.
        --   maximize      the work area, whole; from a half, that half's top
        --                 quarter instead.
        --   restore       the rectangle the window had before its first snap,
        --                 or, from the work area, un-maximises.
        snap = {
            left = "super+left",
            right = "super+right",
            maximize = "super+up",
            restore = "super+down",
            -- The motion a snap moves with. Not `tiling.snap`: a window
            -- gliding to half the screen is this file's own question, kept
            -- apart so the two can be tuned differently, as `fullscreen` and
            -- `maximize` above are kept apart from each other.
            motion = { duration = 220, easing = "outCubic" },

            -- Snapping by dragging, as Windows and macOS do (#455):
            -- `lua/snap.lua`. Drag a window -- by its titlebar, with the drag
            -- modifier, or by a finger -- to an edge of a screen, and a
            -- preview shows where it will go: the left or right edge, that
            -- half of the work area; a corner, that quarter; the top edge,
            -- the whole of it. Let go there and it glides into place; let go
            -- elsewhere and it stays where it is. A snapped window's frame is
            -- told `snapped` (the zone's name, or false), for a pane style to
            -- square its corners by. The keys above mark their snaps the same.
            --
            -- Taken again, a snapped window stays put for
            -- `maximize.restore_after` pixels, as a maximised one does, and
            -- then comes off at the size it had before, under the pointer.
            -- Windows snapped beside each other share a seam with a holder
            -- drawn on it: drag either window's edge there and both resize
            -- together, as a tiled seam does. Only while floating is in
            -- charge: a layout's own drag moves a window between its tiles.
            drag = {
                -- false turns dragging into zones off; the keys above stay.
                enabled = true,
                -- How near an edge of the screen, in logical pixels, the
                -- pointer has to be for its zone: a number of 1 or more,
                -- anything else 8. Only an outer edge has a zone: where two
                -- screens touch, a window dragged across goes on to the
                -- other screen rather than snapping.
                edge = 8,
                -- How far along an edge from a corner, in logical pixels,
                -- that corner's quarter reaches; the rest of the edge is its
                -- half. 0 or more, anything else 120; 0 turns quarters off.
                corner = 120,
                -- Whether the top edge maximises; false leaves only its
                -- corners.
                top = true,
                -- How a window glides into its zone and back off it: as a
                -- tiled window glides into its tile after a drag,
                -- `tiling.snap`, unless it is set here, as `motion` above is.
                --
                --     motion = { duration = 120, easing = "outCubic" },

                -- The scene that draws the preview and the holders, on every
                -- screen over the windows: a name under
                -- `~/.config/solium/qml` or the shipped `qml/`, or a path.
                -- It is handed `zone` (where a window let go now goes:
                -- `monitor`, `kind`, and `x`, `y`, `w`, `h` in that screen's
                -- own pixels; false when none), `seams` (each holder's
                -- `monitor`, `vertical`, `x`, `y`, `w`, `h` and `dragging`),
                -- and the two tables below as `preview` and `divider`.
                scene = "snap/snap.qml",
                -- How the shipped scene draws the preview: its fill, its
                -- border (each "#rrggbb" or "#rrggbbaa") and that border's width, the rounding of its
                -- corners, how far inside the zone it is drawn, and how long,
                -- in milliseconds, it takes to appear, to go and to move from
                -- one zone to the next.
                preview = {
                    fill = "#ffffff24",
                    border = "#ffffff80",
                    border_width = 2,
                    radius = 12,
                    inset = 6,
                    duration = 160,
                },
                -- The holder between snapped windows. `enabled = false`
                -- draws none; the seam still moves both windows. `minimum` is
                -- the narrowest, in logical pixels, a seam leaves a window
                -- whose application names no minimum of its own -- one that
                -- does is held to that, unless `client_limits` above is
                -- "ignore": 1 or more, anything else 120. The rest is how
                -- the shipped scene draws it.
                divider = {
                    enabled = true,
                    minimum = 120,
                    color = "#d4d4d4",
                    thickness = 6,
                    length = 56,
                    opacity = 0.75,
                },
            },
        },

        -- Where a new window goes, and how big, while floating is in charge.
        -- `lua/floating.lua`; a dialog is never placed by this, since a modal
        -- is lifted out of any arrangement already (`dialogs.lua`).
        placement = {
            -- Where a new window goes. "center", the default: the middle
            -- of the focused monitor's work area. "cascade": one `cascade`
            -- step from the last window opened, wherever it is now; the
            -- middle when there is none. "pointer": centred on the pointer,
            -- kept inside the work area. Anything else is read as "center".
            --
            -- Whichever it is, a new window never lands on a spot another
            -- window already holds -- its top-left corner nearer than half a
            -- `cascade` step on both axes -- but steps on by `cascade` until
            -- it finds a free one: a row of new windows steps down and right
            -- rather than piling up (#240).
            policy = "center",
            -- How far each step goes, right and down, in logical pixels: a
            -- number of 1 or more on each axis; anything else is read as 32.
            cascade = { x = 32, y = 32 },
            -- Where a new diagonal starts once the next step would take a
            -- window past the edge of the work area, rather than clamping it
            -- back onto the last spot that fit. "corner", the default: the
            -- work area's top-left plus one `cascade` step -- down only as
            -- far as a window nearly the work area's height leaves room
            -- for -- and one `cascade.x` further right each time that
            -- diagonal fills too. "center": back at the middle, one
            -- `cascade.x` further right for each time it has wrapped, so it
            -- never lands on the first window. Anything else is read as
            -- "corner". Once those diagonals reach the right edge, or have no
            -- room at all (a window nearly the work area's width), a new
            -- window takes the first free spot of a `cascade` grid over the
            -- work area, a row at a time from its top-left. Only when every
            -- spot of that grid is taken -- a window as large as the work
            -- area has only the one -- does a window land on another.
            wrap = "corner",
            -- A new window's share of its monitor's work area on each axis,
            -- when its application asked for no size of its own -- one that
            -- has not shown its first frame yet, which is every window
            -- `sol.spawn` opens (see `open` in docs/modes.md). Capped by the
            -- work area either way, and by the application's own minimum and
            -- maximum once it has one (#115, `sizes.lua`). A number above 0
            -- and at most 1; anything else is read as 0.6.
            size = 0.6,
        },

        -- Atrium, the desktop as a stage and a strip (#449): `lua/atrium.lua`.
        -- The window you use, and its group, stay where they live; every
        -- other group on the desk is a live card in a strip down the left of
        -- the work area, most recent at the top. A card clicked, or reached
        -- any other way -- Alt+Tab, the taskbar, the overview -- brings its
        -- group onto the stage. A card shift-clicked, or dragged onto the
        -- stage, joins the stage's group; a stage window dropped on the strip
        -- leaves it. Only while floating is in charge.
        atrium = {
            -- On whenever floating is in charge. `key` turns it off and on
            -- again until you restart (it survives `super+shift+r`).
            enabled = true,
            key = "super+a",
            -- Where the strip is: "left", a column down the work area, most
            -- recent card at the top; or "bottom", a row centred along it
            -- above the bar, most recent on the left, which leaves the edges
            -- and the bottom corners to window snapping (a strip on the left
            -- takes the left edge).
            side = "left",
            -- The strip's depth, in logical pixels (80 or more): its width
            -- down the left, its height along the bottom. And how many cards
            -- it shows; older groups wait off the edge.
            strip = 220,
            cards = 6,
            -- How the cards stand: degrees turned about their left edge, and
            -- the viewer's distance in pixels, as `sol.present` takes them.
            tilt = 26,
            perspective = 1100,
            -- How far apart, in pixels, the windows of one group are fanned,
            -- up and to the right behind the front one.
            fan = 14,
            card = {
                -- A card's height, as a share of its width.
                aspect = 0.72,
                -- Room under each card for its icons, in pixels.
                spacing = 64,
                -- How opaque the windows behind a group's front window are.
                behind = 0.92,
                -- How large a group's application icons are, in pixels:
                -- side by side over the front window's bottom-left corner.
                icon = 48,
            },
            -- A card under the pointer comes forward: `lift` times larger,
            -- keeping `tilt` of its tilt (0, flat), `shift` pixels out
            -- towards the stage, and the cards above and below it `part`
            -- pixels further away.
            hover = { lift = 1.2, tilt = 0, shift = 28, part = 20 },
            -- A card dragged out of the strip: how far, in pixels, a press
            -- moves before it is a drag, and over how many pixels past the
            -- strip it turns from a card into its windows, flat and at their
            -- own size, the point the pointer holds sliding to the front
            -- window's centre as it turns. A card or window in the hand is drawn
            -- once a frame, easing after the pointer: by `steady`
            -- milliseconds while it is flat -- a mouse is heard every 8 ms or
            -- so, and a fast screen draws two or three frames between, so a
            -- window drawn exactly on it moves in steps -- and more the more
            -- it has turned, up to `smooth` as a full card. And it takes at
            -- least `turn` milliseconds to turn all the way, so a turn the
            -- pointer would make in a frame -- past the end of a row along
            -- the bottom, where the way on to a snapping corner is short --
            -- is drawn over several. Letting go rides `motion`.
            drag = {
                threshold = 8,
                reach = 320,
                steady = 12,
                smooth = 70,
                turn = 150,
            },
            -- "stage": the strip slides off the edge while the stage holds a
            -- window, and comes back while the pointer is at the edge, going
            -- again half a second after it leaves the strip. "overlap": only
            -- while a stage window covers the strip. "never": it stays,
            -- under the windows.
            hide = "stage",
            -- The spring every move of atrium's rides on, and the softer one
            -- the strip slides away on.
            motion = { stiffness = 300, damping = 32 },
            hide_motion = { stiffness = 120, damping = 22 },
        },
    },

    tiling = {
        -- Where a split falls, as a share of the window being divided.
        -- Hyprland calls this dwindle:default_split_ratio.
        split = 0.5,

        -- The smallest a tile may be, frame included, in logical pixels.
        --
        -- A new window that would make a tile smaller than this goes where
        -- `overflow` says instead. And a seam cannot be dragged, or moved from
        -- the keyboard, to make a tile smaller than this. A tile that is
        -- already smaller does not jump when you grab it, and cannot be made
        -- smaller still; it can be grown only while the tiles across the seam
        -- have room to give. So a seam with a tile under this on both sides
        -- does not move at all -- and that is what `"allow"` below usually
        -- makes, since it halves a tile too small to split.
        --
        -- A tile and not an application's own minimum size: a window you
        -- launch from here is given its tile the moment you ask for it,
        -- before its application has started, so there is no application yet
        -- to ask. An application's own minimum is `client_minimum` below.
        --
        -- 0 on a side is no minimum on that side.
        minimum = { w = 160, h = 96 },

        -- Whether an application's own minimum size gets a say (#115). Some
        -- applications will not go under a size -- Firefox has a minimum
        -- width -- and say so. You have the last word, not the application:
        -- this is where you give it.
        --
        -- "respect", the default: a window is laid out at least as large as
        -- its application's minimum wherever the arrangement has the room. It
        -- is given a larger share, taken from the windows beside it down to
        -- their own minimums and `minimum` above, and the share goes back when
        -- the application's minimum does. A new window that would crowd one
        -- goes where `overflow` says. A seam stops where a window beside it
        -- reaches its minimum. And in the scrolling layout, a column is never
        -- narrower than the widest minimum in it.
        --
        -- Where the room is not there, the window is laid out smaller anyway
        -- and its application's picture is cut to the tile. One line in the
        -- log says so, with the numbers, and the window is `cramped = true` in
        -- `sol.windows()` until it has room: docs/modes.md has a bar that shows
        -- it.
        --
        -- "ignore": laid out as though no application had a minimum, which is
        -- how tiling behaved before #115. Anything else is read as "respect".
        client_minimum = "respect",

        -- What a window whose tile is larger than its application's maximum
        -- size does with the rest of the tile.
        --
        -- "center", the default: it is its maximum size, in the middle of the
        -- tile. Dragging its edge still moves the seam, from the tile's edge.
        -- "ignore": it sits in the tile's top-left corner at the size its
        -- application chose, as before #115. Anything else is read as
        -- "center".
        client_maximum = "center",

        -- Applications whose sizes are not believed at all, by app_id: a
        -- Wayland application's own, or an X11 one's WM_CLASS class.
        -- `sol.windows()` lists each window's. A window of one of these is
        -- laid out as though its application had said nothing, minimum and
        -- maximum alike, and a floating drag of it is not held to them either
        -- -- for an application that claims a size it does not mean. For
        -- instance { "steam", "org.gnome.Nautilus" }.
        client_size_ignore = {},

        -- Where a new window goes when splitting the tile under the pointer
        -- would make a tile smaller than `minimum` -- side by side and one
        -- above the other, since a tile with no room one way may have it the
        -- other. Tried in order; the first with room wins.
        --
        --   "largest"    split the largest tile on this workspace that has
        --                room for it
        --   "workspace"  open it on the next empty workspace of the monitor
        --                it opened on. The workspaces are the fixed set
        --                `workspaces` describes, so when none is empty this
        --                step does nothing and the next one runs. A window
        --                that belongs to no workspace in particular is on all
        --                of them, and with `workspaces.follow_new_windows`
        --                off that is every window -- so then none is empty.
        --   "allow"      split the tile under the pointer anyway, below
        --                `minimum`
        --
        -- A list that runs out without placing the window -- one with no
        -- "allow" -- ends in "allow" all the same, with a line in the log: a
        -- window has to go somewhere. Put "workspace" first and a window goes
        -- straight to the next empty workspace once the tile under the pointer
        -- is full; leave "workspace" out and no window ever changes workspace
        -- for want of room.
        --
        -- Only a window being opened overflows, and only while tiling is the
        -- layout in charge. A window already open that goes back into the
        -- arrangement -- tiling switched on, a reload, a monitor change, a
        -- close the application refused -- never leaves its workspace for
        -- this: it takes a tile with room if there is one and a tile under
        -- `minimum` if there is not. A refused window and a dropped one go
        -- back to the tile where they were, whatever its size.
        overflow = { "largest", "workspace", "allow" },

        -- Whether the view goes with a window that opened on another
        -- workspace, the way `super+<n>` takes it there. The keyboard goes to
        -- the window -- for one launched from a binding, once its application
        -- has put up its window; until then it is not on the new window, and
        -- can still be on the one you were working in, a screen away by then.
        --
        -- false opens it there and leaves you, keyboard and all, where you
        -- are. Each window with no room then goes to another empty workspace,
        -- since the one the window before went to is no longer empty --
        -- whether or not it has room -- until none is left empty.
        follow_overflow = true,

        motion = { duration = 240, easing = "outCubic" },
        -- The shorter feel for a window snapping back after a drag.
        snap = { duration = 180, easing = "outCubic" },
        -- When the other windows close up around one you close.
        --
        -- "immediate", the default: the moment you close it. The window fades
        -- out where it stood, in front of its neighbours as they grow into its
        -- space. If the application refuses to go -- an unsaved-changes prompt
        -- -- the window comes back split off whichever window now covers where
        -- it was, which is its old neighbour when nothing else has moved, at
        -- `split` rather than the ratio it had.
        --
        -- The compositor waits a second for an application to go before it
        -- takes the silence for a refusal. One slower than that to quit --
        -- some Electron and Java applications, a browser saving its session --
        -- is put back and then goes, so its neighbours grow, shrink back and
        -- grow again. "when_gone" moves them once.
        --
        -- "when_landed": once the fade has played, as the application is
        -- asked to quit -- the window goes out where it stood, and then the
        -- others close up. A refusal puts it back as "immediate" does.
        --
        -- "when_gone": once the application has actually quit. Its tile stays
        -- reserved for the length of the fade and for however long the
        -- application then takes, and a refusal has nothing to put back. This
        -- is how every close behaved before #128.
        --
        -- Whichever, only while tiling is the layout in charge.
        -- `with_reflow_on_close_when_landed_the_grid_waits_for_the_close_to_land`
        -- and `a_window_that_asks_inside_itself_gets_its_tile_back`.
        --
        -- Anything else is read as "immediate".
        reflow_on_close = "immediate",

        -- What a keyboard move (super+shift+arrows, #150) does with the
        -- window it moves towards: the tile wholly past it that way and level
        -- with it, never one off on a diagonal.
        --
        -- "swap", the default: the two trade tiles, and every split keeps its
        -- axis and its ratio. Where the tile it left is the one that way from
        -- the tile it took, as in a grid, the opposite move puts both back.
        -- niri moves windows this way; sway and Hyprland reshape the tree
        -- instead, which is what a dragged seam does not survive.
        --
        -- "split": the window leaves its tile and splits the neighbour's
        -- across that tile's longer side, as a window opening in it would, as
        -- Hyprland's `movewindow` does. Pressed again, it goes on into the
        -- next one.
        --
        -- At the edge of a monitor either way goes onto the next monitor, in
        -- beside the tile it arrives at. Anything else is named in the log
        -- and read as "swap". `with_tiling_move_split_a_move_goes_into_the_neighbours_split`,
        -- `in_tiling_focus_and_move_reach_the_neighbour_in_each_direction` and
        -- `in_tiling_a_tile_off_on_a_diagonal_is_not_that_way`.
        move = "swap",
    },

    scrolling = {
        -- The widths a column cycles through with super+r, as shares of the
        -- view.
        --
        -- An entry that is not a share of a view -- zero, negative, above 1,
        -- not a number at all -- is dropped with a line in the log, and a list
        -- with nothing usable left falls back to this one. Refused rather than
        -- clamped, for the reason `cursor.size` is: a column at 0.001 of the
        -- screen is as unusable as no column, and nobody meant to ask for one.
        widths = { 1 / 3, 1 / 2, 2 / 3 },
        -- Which of them a new column opens at, and where the cycle starts.
        -- 1-based, the way Lua counts. Past the end of the list is the last
        -- width, with a line in the log.
        default_width = 1,
        motion = { duration = 260, easing = "outCubic" },
        -- The shorter feel for bringing a column into view.
        snap = { duration = 200, easing = "outCubic" },
        -- When the strip closes the gap a window you close leaves: the moment
        -- you close it ("immediate", the default), once its fade has played
        -- ("when_landed"), or once the application has actually quit
        -- ("when_gone", how it was before #128).
        -- A window whose application refuses to go comes back in a column of
        -- its own after the window that was before it; one that was first
        -- comes back first. Anything else is read as "immediate". The same
        -- setting as `tiling.reflow_on_close`, kept apart so the two layouts
        -- can be set differently -- and with the same cost for an application
        -- slower than a second to quit, which closes the gap, opens it and
        -- closes it again.
        reflow_on_close = "immediate",
    },

    workspaces = {
        -- Whether each monitor has its own active workspace.
        --
        -- On, `super+2` switches the screen the pointer is on and leaves the
        -- other showing whatever it was: a reference on the second monitor
        -- stays put while you move around on the first. This is what sway,
        -- Hyprland and niri do, and what most people expect.
        --
        -- Off, one switch moves every screen at once, so a workspace is a
        -- whole desk rather than a screenful. That is GNOME's model, and it is
        -- the right one if you think of your two monitors as one surface you
        -- happen to have cut in half.
        --
        -- Only matters with more than one monitor.
        per_monitor = true,

        -- "horizontal": workspaces sit in a row and slide sideways.
        -- "vertical":   a column, sliding up and down.
        -- "grid":       both, `columns` wide and `rows` tall.
        --
        -- The arrangement decides which way a switch travels, and that is the
        -- whole difference between the three: a workspace to the right of this
        -- one enters from the right, because that is where it is.
        --
        -- It also decides how many there are: `columns` in a row, `rows` in a
        -- column, `columns` times `rows` in a grid -- so four, as shipped.
        arrangement = "horizontal",
        columns = 4,
        rows = 2,
        -- How far apart workspaces sit, as a fraction of the screen. Above 1.0
        -- there is a gap of empty space between them mid-slide, which reads as
        -- distance rather than as a cut.
        spread = 1.06,
        motion = { duration = 300, easing = "outCubic" },
        -- Whether a new window joins the workspace you are looking at.
        follow_new_windows = true,
        -- Whether a shell that is its own program -- a bar or a dock over
        -- wlr-layer-shell -- sees the workspaces, through ext-workspace-v1
        -- (#60): each monitor's group, its workspaces by name and place, and
        -- which it shows. A click there that switches arrives here as the
        -- action `workspaces.go` from the surface "ext-workspace", what the
        -- shipped shell's own workspace buttons send, and this file answers
        -- it. `false` hides them from every client.
        offered = true,
    },

    open = {
        -- The animation a window arrives with.
        --
        -- These read 200 / outCubic / 0.92 until #117, and `open.lua` had never
        -- looked at them: it held 220 / outBack / 0.88 as local constants, so
        -- what was written here described an animation nobody had ever seen.
        -- Wiring the two together meant choosing which pair was the default,
        -- and the script's won -- those are the numbers the animation was
        -- actually tuned against and the ones every session so far has been
        -- watching. Taking the advertised pair instead would have changed how
        -- every window on every machine opens, as a side effect of correcting
        -- a comment.
        motion = { duration = 220, easing = "outBack" },
        -- How small it starts, as a share of the size it ends up. `outBack`
        -- overshoots, so it grows a little past that and settles back.
        scale = 0.88,
    },

    -- Window rules: what an application's windows open as (#56).
    -- `lua/rules.lua`.
    --
    --     windows = {
    --         rules = {
    --             { match = { app_id = "org.telegram.desktop" }, workspace = 4 },
    --             { match = { app_id = "pavucontrol" }, float = true,
    --               size = { w = 720, h = 0.5 }, position = { x = -24, y = 24 } },
    --             { match = { title = "Picture-in-Picture" }, float = true,
    --               above = true, focus = false },
    --         },
    --     },
    --
    -- `match` is "*", or keys that all have to match, each as `sol.windows()`
    -- lists it. Words are exact, "*", or a prefix ending in "*": `app_id`,
    -- `title`, `monitor`, `style`, `class`, `instance`, `x11_type`,
    -- `content_type`. The rest are true or false: `modal`, `fullscreen`,
    -- `maximized`, `focused`, `client_side`, `blur_region`, `accepts_input`.
    -- They are what an effect rule matches a window by (`effects.rules`), but
    -- for its `values`, and a few more.
    --
    -- What a rule says, each key left out if it has nothing to say of it:
    --
    --   workspace    the workspace it opens on, by number. The view and the
    --                keyboard stay where they are, unless `focus = true`.
    --   monitor      the monitor it opens on, by name; one that is not there
    --                changes nothing.
    --   float        true: out of the tiles and the columns, over them, as
    --                `super+shift+space` puts it. false: a dialog among them.
    --   size         `{ w, h }`, frame included, of a window that floats: in
    --                pixels, or up to 1 a share of the work area, which in
    --                floating is the work area less the Atrium's strip.
    --   position     where one that floats goes: "center", or `{ x, y }` in
    --                pixels from the work area's top-left corner, a negative
    --                one from its far side.
    --   above        true: kept above the others (`sol.keep_above`).
    --   focus        false: it does not take the keyboard, neither as it opens
    --                nor by asking nor when the window that had it closes,
    --                until you go to it. true: you go to it,
    --                on whichever workspace it is.
    --   fullscreen   whether it opens fullscreen, whatever it asks itself.
    --   maximized    whether it opens maximised, whatever it asks itself.
    --   pane         the style it is framed in, by name, instead of `pane`;
    --                "none" frames it in nothing.
    --   values       parameters of its frame's own, over `pane_values`:
    --                `{ accent = "#ff5555" }`, which its style reads as
    --                `windowValues.accent` and an effect rule matches by.
    --                Every rule's are merged, key by key.
    --   private      true: in no thumbnail a scene shows (`sol.private`).
    --   morph        the `Solium.morph.name` of an item of a scene it opens out
    --                of and goes back into (`sol.morph`).
    --   frame        "prefer", "force" or "allow": `frames`' policy for the
    --                application.
    --   client_size  false: its own least and largest size are not believed,
    --                as `tiling.client_size_ignore` has it.
    --
    -- The last two are decided before there is a window to ask, so a rule with
    -- one matches by `app_id` alone. How see-through a window is belongs to an
    -- effect rule, which takes the same `match` (docs/ricing.md, "Window
    -- rules").
    --
    -- Every rule that matches counts, and for one key the last wins. They are
    -- read as the window opens and not again, so what you then do with it
    -- stays done; but for `pane` and `values`, which a reload asks again, so
    -- a look can be worked on with the windows open. A list, so yours replaces
    -- this one whole. A key that cannot be read is left out, named by
    -- `solium --check` and in the log.
    windows = {
        rules = {},
    },

    -- Effects: folders of TOML and GLSL in ~/.config/solium/effects/ (yours)
    -- or shipped with Solium, put in a slot of a part of a window by a rule.
    -- See crates/solium/effects/README.md for the folders and docs/ricing.md
    -- for rules. With no rules nothing changes, and costs nothing. The
    -- default pane style, "glass" (`pane` above), brings two rules of its
    -- own: the `glass` effect behind every window it frames, and the `shade`
    -- in front of one without the keyboard, fading with the focus. A rule of
    -- yours for `{ style = "glass" }`, the `pane` part and its `behind` or
    -- `front` slot wins over the style's; `effect = false` there takes it
    -- away.
    effects = {
        -- { match = { app_id = "mpv" }, part = "client", slot = "replace",
        --   effect = { "blur", source = "self" } },
        -- { match = { app_id = "kitty" }, part = "client", slot = "behind",
        --   effect = "blur", memo = true, cut = "below" },
        -- { match = { focused = false }, part = "pane", slot = "front",
        --   effect = "shade", fade = { duration = 240, easing = "outCubic" } },
        --
        -- The first blurs a window's own pixels. The second, with no
        -- `source`, blurs what lies behind a translucent window: the layers
        -- below it (`cut = "background"`: the wallpaper alone, even where
        -- `xray.layers` holds "bottom"), blurred once per monitor and shared
        -- between windows (`memo = false`: each window blurs it alone). The
        -- third darkens the edge of every window without the keyboard, and
        -- its `fade` eases it in as the window loses the keyboard and out as
        -- it gets it back, over 240 ms on `outCubic` (0 to 60000 ms; linear,
        -- outCubic, outBack, inOutQuad, inOutCubic or spring): the
        -- compositor blends the slot's result at another opacity on each
        -- frame and runs nothing for it.
        --
        -- `source = "live"` on a rule whose effect reads the backdrop reads
        -- everything drawn beneath its part instead of the layers below it:
        -- the windows under a bar or a translucent window, which glass then
        -- bends and a blur blurs (#209). It is drawn again only when
        -- something beneath the part changes, at `xray.scale`, and costs
        -- that redraw each frame a window moves under it. `"auto"` is the
        -- same.
        --
        -- A list, so yours replaces this one whole. A set with a broken rule
        -- is refused whole, named on the overlay, and the rules that ran stay.
        -- A pane style's own rules, in its effects.toml, come first: yours win.
        rules = {},
        -- How many numbers an effect's params may be when a geometry or a
        -- pixels effect packs them (1 to 64); one with more is named on the
        -- overlay, never cut.
        limits = { params = 8 },
        -- What a `sol.present` deform draws when its mesh is refused or its
        -- folder is missing (`failed`: "flat", the window undeformed, or
        -- "hide"), and when a reload finds its folder changed mid-flight
        -- (`on_reload`: "flat", or "keep", the version it began with); a
        -- reload that leaves the folder as it was changes nothing. A deform
        -- may say either for itself.
        present = { failed = "flat", on_reload = "flat" },
        -- Effect folders to load with the configuration though nothing
        -- here names them: what a `sol.present` of yours plays, such as
        -- { "curve" }, which its first one would otherwise draw flat.
        load = {},
        -- What a window plays as it opens, closes, is moved and changes
        -- size, in place of the plain motion: an effect, or a link with its
        -- params and its timing, such as
        --
        --   open = { "fold", panels = 2 },
        --   close = { "burn", duration = 800, easing = "inOutQuad" },
        --   resize = "crossfade",
        --   move = { "cloth", stiffness = 300, glide = true },
        --
        -- or a list of { match = { app_id = "kitty" }, effect = … }, where
        -- the later entry that matches wins. `false` is the plain motion.
        -- A close holds nothing up: the layout moves at once and the
        -- application is asked at 190 ms however long the effect plays.
        -- crates/solium/effects/README.md has the rest.
        on = { open = false, close = false, move = false, resize = false },
        -- How far away the viewer of a window bent in three dimensions is,
        -- in logical pixels (100 to 100000): nearer bends it harder to the
        -- eye. A link or a deform may say its own.
        perspective = 1400,
        -- Whether windows and scenes drawn in three dimensions, one after
        -- another with nothing flat between, cover each other pixel by pixel:
        -- two that cross are cut where they meet. Without it each is drawn
        -- whole over the one behind it. `{ samples = 8 }` smooths the line
        -- they meet in more than the 4 of `true` (1, 2, 4 or 8). Nothing is
        -- held while nothing is in three dimensions.
        depth = false,
        -- Windows in three dimensions captured at the size they are seen at:
        -- one far down a room at a part of its own, one in front of you whole.
        -- { most = 2 } also asks the application of one that stays nearer than
        -- its own size for a picture with up to twice as much in it.
        detail = false,
        -- What stands bent, and not only while something plays: a list of
        -- entries, the later one that matches winning. `part` is "pane" (the
        -- window), "popup" (each menu by itself), "surface:<name>",
        -- "layer_shell:<namespace>" or "drag"; `effect` is a folder with a
        -- mesh. A window as a ball, turned with super and the wheel:
        --
        --     bend = {
        --         { match = { app_id = "mpv" }, effect = "sphere",
        --           drive = { turn = { by = "wheel", with = "super", per = 20 } } },
        --     },
        --
        -- docs/ricing.md has the rest: `back`, `spring`, `drive`, `press`.
        bend = false,
        -- What T2 effects read as the backdrop: a sharp picture of these
        -- layers, per monitor, rebuilt only when it changes. It always holds
        -- "background"; "bottom" beside it adds desktop widgets, at the cost
        -- of a rebuild each time one repaints.
        -- `scale = 0.5` builds it at half resolution for good (0.25 to 1). A
        -- picture nothing reads is kept `keep_ms` (0 to 60000) before it is
        -- given back. A window across two monitors reads each monitor's
        -- picture (`straddle = "each"`, a seam at the edge) or its own
        -- monitor's ("own"). A tilted or genied window shows the backdrop
        -- where each of its pixels is drawn (`warped = "drawn"`), or,
        -- cheaper, the backdrop where it rests, bent with it ("rest"). A
        -- window that glides or is dragged always reads it where it is drawn.
        xray = { layers = { "background" }, scale = 1, keep_ms = 2000, straddle = "each", warped = "drawn" },
        -- The part of an effect that reads only the backdrop (a blur) runs
        -- once per monitor and is shared: `split = "resize"` shares it up to
        -- its last pass that changes size (a tint after it stays per
        -- window), "longest" shares the tint too, "off" shares nothing.
        -- A shared result nobody reads is kept `keep_passes` passes (0 to
        -- 3600); `budget_mib` caps what they hold (0 is no cap; 0 to 4096),
        -- past which a window runs its whole effect itself, and a held one
        -- past a lowered cap is given back.
        memo = { split = "resize", keep_passes = 0, budget_mib = 0 },
        -- While a window glides, is dragged or changes size, an effect's own
        -- steps for it (the glass's refraction as it moves, the shade as it
        -- changes size) run again on every frame it moved on, so what shows
        -- through the glass is where the window is on every frame: 0. A
        -- number from 10 to 1000 caps how many times a second they run
        -- instead, for a GPU too weak to run every frame: between, the last
        -- result is drawn where the window is, stretched to its size, so
        -- what shows through the glass trails the window by up to that
        -- long's worth of its motion (at 60 on a 260 Hz monitor, about four
        -- frames), and is exact again within it once the window stops. A
        -- backdrop that changes, or new params, run it at once either way.
        motion_hz = 0,
        -- What is drawn behind a surface whose client asks for what is
        -- behind it to be blurred (#78), through ext-background-effect-v1: a
        -- panel, a dock, a launcher, a dialog of a shell that is its own
        -- program. The client names the region; this names the effect, as a
        -- rule's `effect` does -- "blur" is the shipped folder, and a link
        -- such as { "blur", passes = 4 } or a chain such as
        -- { { "blur" }, { "tint", amount = 0.2 } } works too. It is drawn
        -- behind the surface, cut to the region, ahead of `rules`, so a rule
        -- of yours for the same part and slot wins. `false` draws nothing
        -- for it: match such a surface yourself with `blur_region = true`
        -- and cut by `mask = "region"`, or not at all, and while no rule
        -- does, clients are not offered the protocol.
        client_blur = "blur",
    },

    -- Starting up. The first desktop frame waits until what it shows is
    -- ready (the wallpaper's blur, the shell's materials), so nothing pops
    -- in after it: at most `max_ms` (0 to 10000; 0 never waits), not at all
    -- with `hold = false`, and after every reload too with `on_reload = true`.
    -- With no effects there is nothing to wait for, and nothing waits.
    startup = {
        first_frame = { hold = true, max_ms = 2000, on_reload = false },
    },

    -- A minimized window (#30, `minimize.lua`): `super+m`, `sol.minimize`, or
    -- the application's own button. It goes into a slot at the bottom of its
    -- monitor with the genie, and comes back out of it when it is shown
    -- again. `motion` is how long that takes and on which curve, both ways;
    -- `spread` is how much of the window trails behind it, 0 pulling it in
    -- rigidly and larger values drawing the tail out; `slot` is the size of
    -- the strip it goes into, centred on the bottom edge of the monitor's
    -- work area. The Developer Tweaks panel's genie (`--debug-mode`) plays
    -- the same. A layout leaves a minimized window out and takes it back
    -- where it was; focusing it shows it again. `to_icon` sends a window a
    -- dock that is its own program has placed (its `icon` in `sol.windows()`,
    -- #50) into that icon instead of the slot; `false` keeps the slot for
    -- every window.
    minimize = {
        motion = { duration = 520, easing = "inOutCubic" },
        spread = 1.4,
        slot = { w = 120, h = 24 },
        to_icon = true,
    },
}

-- A list is a table with a [1]; anything else with keys is a section to
-- descend into. Crude, and right for every shape in this file.
local function is_list(value)
    return type(value) == "table" and value[1] ~= nil
end

-- Sections whose key set is not the one written above them.
--
-- `merge` reports every key a user's file sets that these defaults do not
-- define -- which is what catches `tilling = { ... }`. Three sections would be
-- reported wrongly by that rule, and each needs saying out loud rather than
-- being quietly skipped:
--
--   keyboard, cursor   their xkb and cursor keys are left out on purpose,
--                      because leaving them out *means* "whatever the session
--                      already said" -- see their comments. Those key sets
--                      belong to `sol.keyboard` and `sol.cursor_theme` in the
--                      compositor, so they are written out here: the defaults
--                      cannot carry them without changing what leaving them
--                      out means. `keyboard.indicator` is the one key the
--                      defaults do define, and is checked against them.
--   bindings           open by construction. A key combination is whatever you
--                      press, so there is no list to check one against.
--
-- **This table is checked against the compositor, and was wrong when it
-- shipped.** #117 wrote here that a reader growing a key and this list not
-- being updated to match would report that key as a typo, and called that
-- failure loud. It was not loud at all: `active` was missing from the day this
-- was written, `sol.keyboard` has always read it, `init.lua` passes it straight
-- through, and so `keyboard = { layout = "us,ru", active = 2 }` -- the only
-- shape of configuration that has an `active` worth naming -- was told its
-- working setting is read by nothing, and `solium --check` exited 1 over it.
-- Which is worse than the silence #117 replaced: `--check` is sold as "did my
-- configuration work", and one wrong answer there teaches people to stop
-- reading it.
--
-- A hand-restated list drifts, so a comment asking the next person to remember
-- is not the fix. `every_key_a_section_accepts_is_one_the_compositor_reads` in
-- `script.rs` hands each of these functions a table that records what is looked
-- up in it and compares the two sets, in both directions: a key only the
-- compositor reads is a working setting called a typo, and a key only this list
-- has is #117's own fault from the other side.
local open_sections = {
    keyboard = {
        rules = true,
        model = true,
        layout = true,
        variant = true,
        options = true,
        repeat_rate = true,
        repeat_delay = true,
        -- Which of several layouts is live. `sol.keyboard{ active = 2 }` is
        -- also how the cycle binding in `init.lua` switches it.
        active = true,
        -- Caps Lock and Num Lock, on or off. `sol.keyboard{ caps = false }`
        -- from a binding turns Caps Lock off.
        caps = true,
        num = true,
    },
    cursor = { theme = true, size = true, scene = true, hide_on_touch = true },
    -- Left out above, so that a drag with no icon and no scene has no box.
    drag = { size = true },
    -- Both are nil in `lock` above, and a key set to nil is not in the table:
    -- unset, there is no locker of your own, and `native` is decided by that.
    lock = { command = true, native = true },
    -- `click` and `follow` are deliberately absent from `focus` above, so
    -- that leaving either out of a `user.lua` means "nil", not "zero" --
    -- the same reason `keyboard` and `cursor` need naming here rather than
    -- being read off their own defaults.
    focus = { click = true, follow = true },
    -- Mode names are open-ended, the same as a key combination: a mode
    -- outside this file can register any name with `modes.register` and
    -- give `focus.modes`, `focus.after_close` and `resize.modes` entries of
    -- its own.
    ["focus.modes"] = true,
    ["focus.after_close"] = true,
    -- The pane style's own parameters, whose names are the style's.
    pane_values = true,
    ["resize.modes"] = true,
    -- `true` rather than a set of names: everything is accepted.
    bindings = true,
    -- A drag's snap glides with `tiling.snap` unless `motion` says otherwise,
    -- so `motion` is left out above and named here. And the preview's and
    -- the holder's look is the scene's own: a scene of yours may read keys
    -- the shipped one does not.
    ["floating.snap.drag"] = { motion = true },
    ["floating.snap.drag.preview"] = true,
    ["floating.snap.drag.divider"] = true,
}

-- Sections that are `false` until they are written, and the keys one may have
-- then: with no defaults above to be read off, they are named here.
-- `every_key_a_drag_accepts_is_one_the_compositor_reads` compares them with
-- what the compositor reads, both ways.
local moment = { duration = true, easing = true, scale = true, opacity = true }
local optional_sections = {
    ["drag.pick_up"] = moment,
    ["drag.follow"] = { stiffness = true, damping = true },
    ["drag.tilt"] = {
        turn = true,
        lean = true,
        speed = true,
        perspective = true,
        stiffness = true,
        damping = true,
    },
    ["drag.drop"] = moment,
    ["drag.refused"] = {
        duration = true,
        easing = true,
        scale = true,
        opacity = true,
        back = true,
    },
    ["drag.scene"] = { behind = true, front = true, replace = true, margin = true },
    ["drag.size"] = { w = true, h = true },
}

-- The one key a user may write that these defaults deliberately do not define.
-- See the read-across at the bottom of this file.
--
-- Accepted, and deliberately never *suggested*: `nearest` is not shown this
-- table. It used to be, and so `decoraton` was answered with "did you mean
-- decoration", which sends somebody to correct a typo into a spelling that is
-- deprecated -- past the key that actually configures this, which is `pane`. An
-- alias exists so a file written before the rename keeps working, not so a new
-- file can be steered into using it.
local legacy = { decoration = true }

-- Keys the user's file set that nothing here defines, as dotted paths.
local unrecognised = {}

-- The nearest key that does exist, for a key that does not: `lua/nearest.lua`.
local nearest = require("nearest")

-- Merge `over` onto `base`, and say what could not have been meant.
--
-- `path` is where we are, for the report; `accepted` is the extra key set in
-- force here, from `open_sections` -- `true` for a section that accepts
-- anything, a table of names for one whose names live elsewhere, `nil` for the
-- ordinary case where `base` itself is the list of what exists.
--
-- `legacy` is read straight out of the upvalue rather than handed in as an
-- `accepted` set, because the two are accepted for opposite reasons: an
-- `open_sections` name is the current spelling and is worth suggesting, and a
-- legacy name is the old one and is not.
--
-- Checking on the way *in*, before the assignment, because after it the key
-- exists in `base` and the evidence is gone.
local function merge(base, over, path, accepted)
    for key, value in pairs(over) do
        local where = path and (path .. "." .. tostring(key)) or tostring(key)
        -- `legacy` is consulted here and not passed to `nearest`: an old
        -- spelling still works, and is still not what to suggest. Only at the
        -- top level, which is where the alias is.
        local known = accepted == true
            or base[key] ~= nil
            or (accepted and accepted[key])
            or (path == nil and legacy[key])
        if not known then
            local meant = nearest(tostring(key), base, accepted)
            -- Qualified the same way the key is, so the suggestion is something
            -- you can paste: inside `tiling` the fix is `tiling.split`, not
            -- `split`.
            if meant and path then
                meant = path .. "." .. meant
            end
            unrecognised[#unrecognised + 1] = { key = where, meant = meant }
        end
        if type(value) == "table" and type(base[key]) == "table"
            and not is_list(value) and not is_list(base[key]) then
            merge(base[key], value, where, open_sections[where])
        elseif type(value) == "table" and optional_sections[where]
            and not is_list(value) then
            base[key] = merge({}, value, where, optional_sections[where])
        else
            base[key] = value
        end
    end
    return base
end

-- `focus.modes` keeps the shipped entries apart from yours (#128). Merged in
-- place, the two could not be told apart, and a shipped entry outranked your
-- own `focus.follow`: `focus = { follow = false }` still followed the pointer
-- in tiling. So the shipped entries go behind an empty table, which your
-- file's entries are merged into: a plain read finds either --
-- `config.focus.modes.tiling` is "follow" until you say otherwise -- while
-- `rawget`, and `pairs`, find only yours. `modes.lua`'s `follow_for` ranks
-- them. `your_mode_entry_then_your_focus_follow_then_the_shipped_entry_then_the_machine`.
defaults.focus.modes = setmetatable({}, { __index = defaults.focus.modes })

-- `require` searches the user's directory first, so this finds
-- ~/.config/solium/user.lua when there is one and nothing when there is not.
--
-- Having no user file and having a broken one both make `require` fail, and
-- they must not be treated alike: a typo that silently changes nothing is the
-- worst way to lose an afternoon. Only "no such module" is quiet; anything
-- else is raised, so `solium --check` reports it and a reload keeps whatever
-- was already running.
local found, user = pcall(require, "user")
if found then
    if type(user) == "table" then
        merge(defaults, user)
    else
        error("user.lua must return a table, got " .. type(user), 0)
    end
elseif not tostring(user):match("module 'user' not found") then
    error(tostring(user), 0)
end

-- Say what was merged and will never be read.
--
-- `merge` used to validate nothing at all, so a `user.lua` saying `tilling`
-- gained a section by that name, read by nothing, for ever -- and `solium
-- --check`, the one command whose job is answering "did my configuration
-- work", said it loaded fine. It had loaded fine. It was not doing what the
-- file said, and there was no way to tell those two apart from the outside
-- (#117).
--
-- Reported rather than refused. A key nothing reads has no effect by
-- definition, so raising here would trade a setting that does nothing for a
-- session that does not start -- and on a reload, for a session that keeps the
-- *old* configuration while you correct a spelling. `sol.unknown` puts each
-- one in the log for a running session and in front of `solium --check`, which
-- exits non-zero when there is one.
--
-- What this cannot see, stated rather than implied:
--
--   * Lists are replaced whole and never descended into, so the keys inside a
--     `monitors` entry are not checked here. `mode` misspelled as `moed` is
--     merged as written and the monitor keeps its default mode.
--   * `keyboard`, `cursor` and `bindings` are the sections above; the first
--     two are checked against a list this file restates, the other two
--     against nothing: `bindings` because any key combination is one, and
--     `focus.modes`, `focus.after_close` and `resize.modes` because mode
--     names are open-ended the same way (a mode outside this file can
--     register any name). `focus.modes.folating` merges in silently, exactly
--     like a misspelled binding.
--   * A value of the wrong *type* is not this check's business. `gap = "12"`
--     is a recognised key and passes.
for _, entry in ipairs(unrecognised) do
    sol.unknown(entry.key, entry.meant)
end

-- `pane` was called `decoration` when a style was a single QML file rather
-- than a folder. Merging a user.lua that sets the old key leaves `pane` at its
-- default, so without this the setting would silently stop working -- which is
-- the worst way to lose an afternoon, and the thing the alias exists to
-- prevent. Read across only when the new name was not also given: someone who
-- wrote both meant the one they had to look up.
if found and type(user) == "table" and user.decoration ~= nil and user.pane == nil then
    defaults.pane = user.decoration
end

-- And the old key does not survive into the table the compositor reads.
-- `merge` above copied it in, so without this the configuration carries both
-- `pane` and a `decoration` that is no longer a setting -- inert today, and
-- exactly what a later pass validating `pairs(config)` would flag against a key
-- the compositor itself wrote. Unconditional: the read-across above takes its
-- value from `user`, never from here.
defaults.decoration = nil

return defaults
