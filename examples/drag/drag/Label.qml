// In front of what is dragged: what would be done with it, under the icon.
import QtQuick
import Solium

Item {
    id: root

    readonly property var words: ({ "copy": "Copy", "move": "Move", "ask": "Ask" })
    readonly property string says: Solium.drag.state === "refuses" ? "Not here"
                                 : Solium.drag.state === "accepts" ? words[Solium.drag.action] ?? ""
                                 : ""
    // Kept while it fades, so that it does not empty on its way out.
    property string shown: ""
    onSaysChanged: if (says !== "") shown = says

    Rectangle {
        anchors.horizontalCenter: parent.horizontalCenter
        y: Solium.drag.margin + Solium.drag.height + 8
        width: word.implicitWidth + 24
        height: 28
        radius: 14
        color: Solium.drag.state === "refuses" ? "#e5484d" : "#1f9d5b"
        opacity: root.says === "" ? 0 : 1
        Behavior on opacity { NumberAnimation { duration: 140 } }
        Behavior on color { ColorAnimation { duration: 140 } }

        Text {
            id: word
            anchors.centerIn: parent
            text: root.shown
            color: "white"
            font.pixelSize: 14
            font.weight: Font.DemiBold
        }
    }
}
