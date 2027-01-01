import QtQuick
import Solium

// The bar: a pill with the time. A tap opens the switcher.
Item {
    id: bar

    property date now: new Date()

    Timer {
        interval: 1000; running: true; repeat: true
        onTriggered: bar.now = new Date()
    }

    Rectangle {
        id: pill

        anchors { top: parent.top; topMargin: 8; horizontalCenter: parent.horizontalCenter }
        width: clock.implicitWidth + 36
        height: 32
        radius: height / 2
        color: "#4014161c"
        Solium.material: "glass"

        // The same thing as the switcher's card: when that is active the pill
        // becomes it, and comes back when it is not.
        Solium.morph.name: "switcher"

        Text {
            id: clock
            anchors.centerIn: parent
            color: "white"
            font.pixelSize: 15
            text: Qt.formatTime(bar.now, "hh:mm")
        }

        TapHandler { onTapped: bar.Solium.send("switcher", true) }
    }
}
