# A window as a material

Super+O rolls the focused window up into a ball. Pull it to turn it, press it,
or Super+O again, and it opens where it was. It is the window all the way, live,
and there is never another beside it. Turn it round half way, let it be resized
or closed while it is a ball: nothing waits for the end of anything.

- `qml/Ball.qml` is the motion. `Thumbnail { texture: true; instead: true }` is
  the window as a texture; everything after it is ordinary Qt Quick 3D.
- `qml/ball.vert` puts each piece of the sheet between the flat window and the
  ball, and `qml/ball.frag` draws the window's pixels with some light on them.
  Another shape is another `ball.vert`.
- `user.lua` says which window, and by which key.

Copy `user.lua` and `qml/` to `~/.config/solium`. It needs Qt Quick 3D
(`qt6-qtquick3d` on Fedora) and scenes drawn on the GPU, as they are by default.
What to mind in a motion of your own is in
[docs/shell-boundary.md](../../docs/shell-boundary.md#window-material).
