// Slate: a plain card whose look is your configuration's to say. Copy this
// folder to ~/.config/solium/qml/panes/slate/ and, in user.lua:
//
//     pane = "slate",
//     pane_values = { accent = "#8be9fd", thickness = 2, radius = 12 },
//     windows = { rules = {
//         { match = { app_id = "kitty" }, values = { accent = "#ff79c6" } },
//     } },
//
// Its parameters: `accent`, the edge of the window with the keyboard; `edge`,
// of the rest; `surface`, the card; `ink`, the title; `thickness` of the edge,
// 0 to 4; `radius` of a window that floats. Each is read from this window's
// own values first, then from every window's. Nothing is built again when one
// changes, so the Behaviors below animate it.

import QtQuick
import Solium

PaneStyle {
    id: slate

    readonly property color accent: windowValues.accent ?? values.accent ?? "#7aa2f7"
    readonly property color edge: windowValues.edge ?? values.edge ?? "#3b4261"
    readonly property color surface: windowValues.surface ?? values.surface ?? "#1f2335"
    readonly property color ink: windowValues.ink ?? values.ink ?? "#c0caf5"

    // Square in a tile, where its neighbours are, and round over them.
    readonly property real round: tiled || maximized || fullscreen
        ? 0 : Math.max(0, windowValues.radius ?? values.radius ?? 12)
    property real corner: round
    Behavior on corner { NumberAnimation { duration: 180; easing.type: Easing.OutCubic } }

    // What the style reserves does not change; the edge is drawn inside it.
    readonly property real thickness:
        Math.max(0, Math.min(4, windowValues.thickness ?? values.thickness ?? 2))
    property real line: thickness
    Behavior on line { NumberAnimation { duration: 180; easing.type: Easing.OutCubic } }

    insets.top: 30
    insets.right: 4
    insets.bottom: 4
    insets.left: 4
    clientSideInsets.top: 4
    clientSideInsets.right: 4
    clientSideInsets.bottom: 4
    clientSideInsets.left: 4

    // The client's corners follow the card's, a border further in.
    client.radius: Math.max(0, corner - 4)
    client.radiusTopLeft: clientSide ? Math.max(0, corner - 4) : 0
    client.radiusTopRight: clientSide ? Math.max(0, corner - 4) : 0

    Layer {
        name: "card"
        depth: "behind"

        Rectangle {
            anchors.fill: parent
            radius: slate.corner
            antialiasing: true
            color: slate.surface
            border.width: slate.line
            border.color: slate.focused ? slate.accent : slate.edge
            Behavior on border.color { ColorAnimation { duration: 180 } }
        }
    }

    Layer {
        name: "bar"
        depth: "frame"
        dormant: slate.clientSide

        Text {
            x: 14
            width: parent.width - 28
            height: 30
            verticalAlignment: Text.AlignVCenter
            elide: Text.ElideRight
            text: slate.title
            color: slate.ink
            opacity: slate.focused ? 1 : 0.6
            font.pixelSize: 13
        }
    }
}
