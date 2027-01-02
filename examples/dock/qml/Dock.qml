// A dock whose icons are their windows. Nothing here says how long anything
// takes, or when anything is to be hidden: an icon says where it is, and how
// much of it is left as it becomes the window.
import QtQuick
import Solium

Item {
    id: dock
    property var pinned: []
    readonly property var apps: { Apps.count; return pinned.filter(id => Apps.get(id).valid); }

    Rectangle {
        anchors.horizontalCenter: parent.horizontalCenter
        anchors.bottom: parent.bottom
        anchors.bottomMargin: 8
        width: places.width + 16; height: 64; radius: 20
        color: "#e01a1c22"
        Row {
            id: places
            x: 8; y: 8; spacing: 8
            Repeater {
                model: dock.apps
                Program {}
            }
        }
    }

    // A program: its icon while it has no window, and its windows, the first
    // of them where the icon was.
    component Program: Item {
        id: program
        required property string modelData
        readonly property string icon: "image://solium/icon/" + Apps.get(modelData).icon + "?size=128"
        width: Math.max(1, list.count) * 56 - 8; height: 48
        WindowList { id: list; app: program.modelData; monitor: Solium.monitor.name }
        Image {
            width: 48; height: 48
            visible: list.count === 0
            source: program.icon
            TapHandler { onTapped: Solium.send("apps.launch", { id: program.modelData }) }
        }
        Repeater {
            model: list
            Item {
                id: place
                required property var model
                required property int index
                x: index * 56; width: 48; height: 48
                // The window is out: a press on its place calls it back.
                Rectangle { anchors.centerIn: parent; width: 6; height: 6; radius: 3; color: "#80ffffff" }
                TapHandler { enabled: card.away; onTapped: card.close() }

                WindowCard {
                    id: card
                    anchors.fill: parent
                    window: place.model.id
                    radius: 12; windowRadius: 12
                    material: "blur" // as the windows have behind them
                    // The icon is on paper as soon as it grows, and is gone
                    // from it before the window comes: nothing is seen through
                    // anything else. The shipped frames have no icon of the
                    // program; where yours do, say where with `pinTo`, draw the
                    // icon at `pinned`, and it need not go at all.
                    color: Qt.rgba(0.1, 0.11, 0.13, Math.min(1, 40 * spread) * Math.min(1, 4 * (1 - spread)))
                    shown: Math.max(0, Math.min(1, 6 * (spread - 0.08)))
                    Image {
                        anchors.centerIn: parent
                        width: Math.min(parent.width, parent.height); height: width
                        source: program.icon
                        opacity: 1 - Math.max(0, Math.min(1, 20 * (card.spread - 0.03)))
                        visible: opacity > 0
                    }
                }
            }
        }
    }
}
