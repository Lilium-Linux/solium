import QtQuick
import Solium

// The same clock, as a window.
Rectangle {
    id: clock

    property date now: new Date()

    color: "#1b1d24"
    focus: true
    Keys.onEscapePressed: Solium.send("clock")

    Timer { interval: 1000; running: true; repeat: true; onTriggered: clock.now = new Date() }

    Face {
        anchors { top: parent.top; topMargin: 32; horizontalCenter: parent.horizontalCenter }
        width: 200
        now: clock.now
        Solium.morph.part: "face"
    }
    Text {
        anchors { top: parent.top; topMargin: 252; horizontalCenter: parent.horizontalCenter }
        color: "white"; font.pixelSize: 44; font.weight: Font.Medium
        text: Qt.formatTime(clock.now, "hh:mm")
        Solium.morph.part: "time"
    }
    Text {
        anchors { top: parent.top; topMargin: 312; horizontalCenter: parent.horizontalCenter }
        color: "#9aa0ad"; font.pixelSize: 15
        text: Qt.formatDate(clock.now, "dddd, d MMMM")
    }
}
