# A dock whose icons are their windows

A program's icon grows into its window, and the window put away comes back to
be the icon. Press it, or pull it up by hand, slowly or with a throw; catch it
on its way, or turn it round.

- `WindowCard` is the whole of it: an item that is a window. It is never there
  beside the window, and nothing is timed.
- The icon is laid out by the size the card has in this frame, and faded by
  `card.progress`, how much of it is the window.

Copy `user.lua` and `qml/` to `~/.config/solium`, and name your own programs in
`pinned`, by their desktop files' names, which is what most windows call
themselves too. What `WindowCard` can do, and how to
make a transition of your own without it, is in
[docs/shell-boundary.md](../../docs/shell-boundary.md#window-card).
