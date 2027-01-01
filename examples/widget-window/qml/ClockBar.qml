import QtQuick
import Solium

// The bar: a clock that opens as a window.
Item {
    id: bar

    property date now: new Date()

    Timer { interval: 1000; running: true; repeat: true; onTriggered: bar.now = new Date() }

    // The item's place, which stays while the item is out: a press on it
    // takes the window back.
    Item {
        anchors { top: parent.top; topMargin: 8; right: parent.right; rightMargin: 24 }
        width: item.implicitWidth; height: 32

        TapHandler { onTapped: bar.Solium.send("clock") }

        Rectangle {
            id: item

            implicitWidth: row.implicitWidth + 22
            anchors.fill: parent
            radius: 16
            color: "#1b1d24"
            // This item and the window `morph = "clock"` are one thing.
            Solium.morph.name: "clock"

            Row {
                id: row
                anchors { verticalCenter: parent.verticalCenter; left: parent.left; leftMargin: 6 }
                spacing: 8
                // What is in both is one item that goes along.
                Face { width: 20; now: bar.now; Solium.morph.part: "face" }
                Text {
                    anchors.verticalCenter: parent.verticalCenter
                    color: "white"; font.pixelSize: 14; font.weight: Font.Medium
                    text: Qt.formatTime(bar.now, "hh:mm")
                    Solium.morph.part: "time"
                }
            }
        }
    }
}
