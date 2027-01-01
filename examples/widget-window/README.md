# A widget that opens as a window

A clock in a bar. A click on it, or `super+c`, and it goes out of the bar as a
window; a click on its empty place, Escape, or closing the window brings it
back. Turn it round half way and it goes back from there.

- `Solium.morph.name: "clock"` on the item, and `morph = "clock"` on the window,
  make the two one thing.
- `Solium.morph.part` names what is in both: the face and the time go along.
- `sol.window` opens a scene as an ordinary window: move it, tile it, and it
  goes back from where it is.

Copy `user.lua` and `qml/` to `~/.config/solium`. What each of these can do is
in [docs/shell-boundary.md](../../docs/shell-boundary.md#window-morph).
