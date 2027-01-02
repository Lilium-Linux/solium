// The one layer of `panes/proximity`: a border, thin until you approach.

import QtQuick
import Solium

Item {
    id: frame

    // What this layer paints, set by the compositor from the `insets` that
    // `Pane.qml` declares. A style reserves space once for the whole pane, so
    // the number lives in the manifest and every layer is told it — the space
    // reserved and the space painted cannot be two different numbers, which is
    // what putting `insets` on `PaneStyle` rather than on `Layer` was for.
    //
    // Zero is what this reads if the file is built outside a pane — by
    // `--check-qml`, say — and drawing nothing is the honest answer there.
    property int insetTop: 0
    property int insetRight: 0
    property int insetBottom: 0
    property int insetLeft: 0

    // As wide as the narrowest side: all four are the same but while the
    // window's frame gives way to another style's, which reserves more at the
    // top than at the sides, and the ring is not to swell to that.
    // `decoration::tests::a_ring_does_not_swell_to_the_next_styles_titlebar`.
    readonly property int ring: Math.min(insetTop, insetRight, insetBottom, insetLeft)

    property string title: ""
    property bool focused: false
    property bool pointerInside: false
    property int contentWidth: 0
    property int contentHeight: 0

    property string action: ""
    property string hovered: ""

    // Opaque at rest too, in the theme's edge greys: drawn see-through, the
    // hairline took the colour of whatever was behind the window
    // (`tests/scenarios/pane-proximity-drawn.lua`).
    Rectangle {
        anchors.fill: parent
        color: "transparent"
        radius: 0
        border {
            width: frame.pointerInside ? frame.ring : 1
            color: frame.pointerInside
                   ? Theme.accent
                   : (frame.focused ? Theme.edge : Theme.edgeInactive)
        }

        // Both at once, and slowly enough to read as the window noticing you
        // rather than as a flicker.
        Behavior on border.width { NumberAnimation { duration: 160; easing.type: Easing.OutCubic } }
        Behavior on border.color { ColorAnimation { duration: 160 } }
    }
}
