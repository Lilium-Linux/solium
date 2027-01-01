# A small shell

A bar's pill and a window switcher, in one `user.lua` and two scenes. `super`
and the space bar, or a click on the pill, open the switcher.

- The pill and the card are glass the compositor draws behind them
  (`Solium.material`).
- The switcher shows every window live (`Thumbnail`).
- The pill becomes the card and goes back into it (`Solium.morph`), from
  wherever it is when it is sent back.
- The two scenes agree through one published value (`sol.publish`), and send
  what a press means to the configuration (`Solium.send`).

Copy `user.lua` and `qml/` to `~/.config/solium`. What each of these can do is
in [docs/shell-boundary.md](../../docs/shell-boundary.md).
