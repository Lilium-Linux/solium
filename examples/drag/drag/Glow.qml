// Behind what is dragged: a soft light, its colour what is under it.
//
// The scene is as big as the icon and `drag.scene.margin` more on every side,
// so the icon is at (Solium.drag.margin, Solium.drag.margin) in it.
import QtQuick
import Solium

Item {
    id: root

    readonly property string state_: Solium.drag.state
    readonly property color lit: state_ === "accepts" || state_ === "dropping" ? "#4ce08a"
                               : state_ === "refuses" || state_ === "returning" ? "#ff5d5d"
                               : "#8ab4ff"
    property color light: lit
    Behavior on light { ColorAnimation { duration: 160 } }
    property real reach: state_ === "accepts" ? 1 : 0.7
    Behavior on reach { NumberAnimation { duration: 220; easing.type: Easing.OutCubic } }

    // Rounded rectangles, each a little larger and fainter: a light that is
    // drawn alike by either of Qt's renderers.
    Repeater {
        model: 14
        Rectangle {
            required property int index
            readonly property real out: root.reach * Solium.drag.margin * (index + 1) / 14
            x: Solium.drag.margin - out
            y: Solium.drag.margin - out
            width: Solium.drag.width + 2 * out
            height: Solium.drag.height + 2 * out
            radius: 10 + out
            color: Qt.rgba(root.light.r, root.light.g, root.light.b, 0.055)
        }
    }

    // A drag with no icon is a small card of its own.
    Rectangle {
        visible: !Solium.drag.icon
        x: Solium.drag.margin
        y: Solium.drag.margin
        width: Solium.drag.width
        height: Solium.drag.height
        radius: 12
        color: "#f4f4f7"
        Text {
            anchors.centerIn: parent
            width: parent.width - 12
            horizontalAlignment: Text.AlignHCenter
            elide: Text.ElideRight
            font.pixelSize: 13
            color: "#33343a"
            text: (Solium.drag.mimeTypes[0] ?? "").split(/[;/]/)[0]
        }
    }
}
