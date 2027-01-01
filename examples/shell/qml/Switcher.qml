import QtQuick
import Solium

// Every window live, on a card of glass that the bar's pill grows into.
Item {
    id: root

    readonly property bool open: Solium.data.switcher ?? false

    // A press beside the card closes it.
    MouseArea {
        anchors.fill: parent
        enabled: root.open
        onClicked: root.Solium.send("switcher", false)
    }

    Rectangle {
        id: card

        anchors.centerIn: parent
        width: Math.max(320, row.implicitWidth + 48)
        height: 236
        radius: 28
        color: "#5014161c"
        Solium.material: "glass"
        Solium.morph.name: "switcher"
        Solium.morph.active: root.open

        WindowList { id: windows }

        Row {
            id: row
            anchors.centerIn: parent
            spacing: 20
            Repeater {
                model: windows
                Column {
                    required property var model
                    spacing: 10
                    Thumbnail {
                        window: model.id
                        height: 148
                        width: height * sourceWidth / Math.max(1, sourceHeight)
                        radius: 14
                        color: "#a0101216"
                        TapHandler { onTapped: root.Solium.send("switch-to", model.id) }
                    }
                    Text {
                        width: parent.width
                        horizontalAlignment: Text.AlignHCenter
                        elide: Text.ElideRight
                        color: "white"
                        font.pixelSize: 14
                        text: model.title
                    }
                }
            }
        }
    }
}
