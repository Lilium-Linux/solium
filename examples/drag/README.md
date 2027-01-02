# What is dragged, held like a card

Drag a file, a tab or a piece of text. The icon the application gives it lifts
as it is picked up and leans into the way it is carried. Behind it is a light,
blue until something is under it, green over what would take it and red over
what would not; a label says "Copy", "Move" or "Not here". Over what refuses it
the icon turns to ash, and let go there it flies back to where it was picked
up. A drag that has no icon gets a small card of its own.

All of it is configuration:

| File | What it is |
|---|---|
| `user.lua` | how it moves (`drag`), which scenes are drawn with it, and the rule that puts the effect on it |
| `drag/Glow.qml` | the light behind it, and the card of a drag with no icon |
| `drag/Label.qml` | the word under it |
| `effects/ashes/` | the shader, an effect folder as any other |

Copy `drag/` and `effects/ashes/` into `~/.config/solium/` and take the two
tables of `user.lua` into your own. `super+shift+r` loads it; an edit of a
scene or a shader is drawn from the next drag on with no reload, or in the one
under way.

[Your own drag](../../docs/ricing.md#your-own-drag) has every setting and
everything a scene is told.
