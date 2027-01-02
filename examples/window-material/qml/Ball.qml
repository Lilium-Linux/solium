import QtQuick
import QtQuick3D
import QtQuick3D.Helpers
import Solium

// A window that rolls up into a ball, is turned by hand, and opens again where
// it was. Everything that is particular to this motion is in this file.
Item {
    id: scene

    readonly property int wanted: Solium.data.ball ?? 0
    // The window it is about, until it is back in its place.
    property int held: 0
    // 0 is the window where it is, 1 a ball. One number, which may turn round
    // at any moment, so there is nothing to interrupt.
    property real ball: 0
    property real turn: 0
    property real tilt: 0

    onWantedChanged: {
        if (wanted !== 0 && ball === 0)
            held = wanted;
        ball = wanted !== 0 ? 1 : 0;
    }
    onBallChanged: {
        if (ball === 0 && wanted === 0)
            held = turn = tilt = 0;
    }
    Behavior on ball { SpringAnimation { spring: 4; damping: 0.55; epsilon: 0.0006 } }

    // The window. It is not seen itself: the sheet below is made of it. The
    // real one is gone from the desktop in the frame the sheet has its picture,
    // and back in the frame the sheet goes.
    Thumbnail {
        id: live
        window: scene.held
        visible: false
        texture: true
        instead: true
        // Closed on its way, by its application or by a key: what is left of it
        // is the scene's, to end as it likes.
        onClosedChanged: if (closed) gone.start()
    }
    NumberAnimation {
        id: gone
        target: sheet
        property: "left"
        from: 1; to: 0
        duration: 260
        easing.type: Easing.InQuad
        onFinished: {
            scene.held = 0;
            sheet.left = 1;
            Solium.request("ball-home");
        }
    }

    View3D {
        anchors.fill: parent
        visible: live.ready
        environment: SceneEnvironment {
            backgroundMode: SceneEnvironment.Transparent
            antialiasingMode: SceneEnvironment.MSAA
            antialiasingQuality: SceneEnvironment.High
        }
        // Placed so that a unit at the depth of the desktop is a pixel of it.
        PerspectiveCamera {
            fieldOfView: 30
            z: scene.height / 2 / Math.tan(Math.PI / 12)
            clipFar: 2 * z
        }
        Model {
            id: sheet
            // How much of it is left, once its window has closed.
            property real left: 1
            x: live.place.x + live.place.width / 2 - scene.width / 2
            y: scene.height / 2 - live.place.y - live.place.height / 2
            scale: Qt.vector3d(left, left, left)
            eulerRotation: Qt.vector3d(scene.tilt * scene.ball, scene.turn * scene.ball, 0)

            // A flat sheet of many small pieces, made once. Where each of them
            // goes is the vertex shader's.
            geometry: ProceduralMesh {
                readonly property int across: 64
                readonly property int down: 40
                function each(make) {
                    const all = [];
                    for (let j = 0; j <= down; ++j)
                        for (let i = 0; i <= across; ++i)
                            all.push(make(i / across, j / down));
                    return all;
                }
                positions: each((u, v) => Qt.vector3d(u - 0.5, 0.5 - v, 0))
                uv0s: each((u, v) => Qt.vector2d(u, v))
                indexes: {
                    const all = [], row = across + 1;
                    for (let j = 0; j < down; ++j)
                        for (let i = 0; i < across; ++i) {
                            const at = j * row + i;
                            all.push(at, at + row, at + 1, at + 1, at + row, at + row + 1);
                        }
                    return all;
                }
            }
            materials: CustomMaterial {
                property real ball: scene.ball
                property size area: Qt.size(live.place.width, live.place.height)
                property TextureInput window: TextureInput {
                    texture: Texture { sourceItem: live }
                }
                shadingMode: CustomMaterial.Unshaded
                cullMode: Material.NoCulling
                depthDrawMode: Material.AlwaysDepthDraw
                sourceBlend: CustomMaterial.One
                destinationBlend: CustomMaterial.OneMinusSrcAlpha
                vertexShader: "ball.vert"
                fragmentShader: "ball.frag"
            }
        }
    }

    // The ball in the hand: pulled round, and pressed to go home.
    Item {
        visible: live.ready && scene.wanted !== 0
        readonly property real across: 0.64 * Math.min(live.place.width, live.place.height)
        x: live.place.x + (live.place.width - across) / 2
        y: live.place.y + (live.place.height - across) / 2
        width: across
        height: across
        DragHandler {
            target: null
            xAxis.onActiveValueChanged: delta => scene.turn += delta * 0.4
            yAxis.onActiveValueChanged: delta => scene.tilt += delta * 0.4
        }
        TapHandler { onTapped: Solium.request("ball-home") }
    }
}
