import QtQuick

// A clock's face, at any size.
Rectangle {
    id: face

    property date now: new Date()
    readonly property real minutes: now.getMinutes() + now.getSeconds() / 60

    height: width
    radius: width / 2
    color: "#f4f1ea"

    component Hand: Rectangle {
        property real reach: 0.3
        x: face.width / 2 - width / 2
        y: face.height / 2 - height
        width: Math.max(1.5, face.width * 0.045)
        height: face.width * reach
        radius: width / 2
        color: "#1b1d24"
        transformOrigin: Item.Bottom
    }
    Hand { reach: 0.26; rotation: (face.now.getHours() % 12 + face.minutes / 60) * 30 }
    Hand { reach: 0.38; rotation: face.minutes * 6; color: "#e2572b" }
}
