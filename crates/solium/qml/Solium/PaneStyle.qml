// A pane's whole appearance: its layers, and what they reserve.
//
// The entry point of a style bundle. `Pane.qml` in a folder under `panes/`
// declares one of these; the compositor reads it, then instantiates each
// Layer's content as its own scene.
//
//     import QtQuick
//     import Solium
//
//     PaneStyle {
//         insets.top: 32
//         requires: ["gpu"]
//
//         Layer { depth: "behind"; bleed: 200; Glow { anchors.fill: parent } }
//         Layer { depth: "frame";  source: "Frame.qml" }
//         Layer { depth: "above";  bleed: { top: 160 }; source: "Spikes.qml" }
//     }
//
// It is QML rather than Lua on purpose: style lives in QML, Lua configures the
// compositor. It also means a simple style is one file with inline layers and
// a complex one is a folder, with no format to migrate between.
//
// `style::load` reads `insets`, `requires`, the Layer children and
// `client.radius`, which becomes an effect on the client's own texture.
// `client.shadow` is still reserved and read by nobody.
//
// The same file is loaded twice over, for two different jobs. As a *manifest*
// it is built at 1x1, asked what it declares and never drawn — `layerIndex`
// stays -1 and nothing in it is parented. As a *layer* it is built once more
// per inline layer, with `layerIndex` set to the one it is drawing, and that
// instance is a real scene that really renders. See `showOneLayer` below.

import QtQuick

Item {
    id: style

    // Space reserved from the client, once, for the whole style.
    //
    // Not per layer: the client is placed once and every layer sees the same
    // client rect, so three layers each declaring insets would be three
    // answers to one question.
    //
    // Declared once here and *handed to every layer*: the compositor writes
    // these four back onto each layer's own root as `insetTop`, `insetRight`,
    // `insetBottom` and `insetLeft`, once at build, exactly as it does with
    // `bleedLeft` and `bleedTop`. A delegated layer is its own scene with no
    // parent to read them off, and a bar that has to know how tall its own
    // band is would otherwise need a second copy of the number — which is the
    // disagreement this property being on `PaneStyle` exists to prevent. An
    // inline layer is already inside this object and reads `insets.top`
    // directly. This object declares none of the flat four, so they reach only
    // a delegated layer that declares them on its own root.
    //
    // The same four names a single QML file under `decorations/` declares, and
    // deliberately: there the compositor *reads* them, because that file is
    // the only place a decoration's insets exist. So a decoration converted
    // into a bundle keeps every binding it already had, and the direction the
    // number travels is the only thing that changed.
    property Insets insets: Insets {}

    // What the frame reserves instead around a window whose application
    // draws its own titlebar (#462): a GTK4 or libadwaita headerbar,
    // Firefox's tabs, any client that asks to draw its own or never says
    // (`frames` in config.lua decides which). None unless the style says, so
    // the frame around such a window is its border, its shadow, its corners
    // and its focus, and the bar is the application's. Read once, as
    // `insets` is, and handed to every layer as the four `inset…` of a frame
    // built for such a window, so a layer that paints from them draws nothing
    // where the application's bar is.
    property Insets clientSideInsets: Insets {}

    // Whether this frame is around a window whose application draws its own
    // titlebar, written once when the frame is built (#462): a frame of the
    // other kind is built again. A layer reads it to leave out the bar and
    // keep the rest, and `client.radius…` may follow it, so the window's
    // corners are cut round where the style's bar would have met it.
    property bool clientSide: false

    // What the style needs from the machine it is loaded on, and is refused
    // for wanting if it cannot have it.
    //
    // The software scene graph does not implement `ShaderEffect` and `Canvas`
    // appears not to paint on it; the GPU path does both. So which QML is
    // legal depends on which path Qt came up on, and without this a style
    // written on one hands a white rectangle to the other in silence.
    // `["gpu"]` is the only term today. Absent means portable.
    //
    // A list rather than a flag, so `["gpu", "effects/2"]` is versioning
    // through the same mechanism rather than a second one.
    //
    // Read by `style::load`, which refuses the bundle when a term cannot be
    // had — including one it has never heard of, since a style naming that was
    // written against a later build and the likeliest reading is "there is
    // something here you do not know how to draw". Leaving a term out is how a
    // style says it would merely *like* something.
    property list<string> requires: []

    // What is done to the client's own surface, rather than around it.
    //
    // `radius` is read: `style::load` turns a non-zero one into an effect
    // drawn inline, each of the client's surfaces through a program where it
    // is. Zero is *no effect* and not an effect that rounds by nothing — the
    // difference is a program on every surface of every window, so a style
    // that leaves this alone costs exactly what it did before the property
    // existed. `shadow` is the same shape and is still
    // reserved: it derives from the node's silhouette rather than masking it,
    // and nothing draws it yet.
    //
    // **Each corner can also be declared on its own**, with `radiusTopLeft`,
    // `radiusTopRight`, `radiusBottomLeft` and `radiusBottomRight`. Each
    // defaults to `radius`, so one key still means all four and the ordinary
    // case is exactly what it was; naming one overrides that corner alone.
    //
    //     client.radius: 12
    //     client.radiusTopLeft: 0
    //     client.radiusTopRight: 0
    //
    // A square top and a rounded bottom, which is `panes/flush/` — the shape a
    // titlebar can sit flush on. Four named keys rather than a list, because a
    // corner is a named thing: `radiusTopLeft` cannot be given in the wrong
    // order, and a style that wants one of them writes one line.
    //
    // **A zero has to be written out and cannot be left implied.** Squaring a
    // corner is half of what these are for, so `0` is a value someone means;
    // "not declared" is therefore spelled `-1` internally, which is the only
    // way the compositor can tell a corner squared on purpose from one that
    // was never mentioned and should follow `radius`. See `ClientTreatment`.
    //
    // Declared once here and *handed to every layer*, exactly as `insets` are
    // and for the same reason: the compositor writes all four back onto each
    // layer's own root as `clientRadiusTopLeft`, `clientRadiusTopRight`,
    // `clientRadiusBottomLeft` and `clientRadiusBottomRight`, in logical
    // pixels, at build — on every layer of every style, zeroes included.
    //
    // **And per window, as a binding says.** These may be bound to anything
    // this object is told about its window — `client.radius: maximized ? 0 :
    // 12`, or `windowValues.snapped ? 0 : 12` — and the compositor follows
    // the binding for that window (a `Behavior` frame by frame), cutting its
    // client to the new corners and writing them to every one of its layers
    // again (#454). It reads them from a `PaneStyle` told what the layers
    // are told: the first inline layer's, or this file built once more for
    // the window, at 1x1 and never drawn, when every layer is a file.
    //
    // It writes `clientRadius` too, which survives all of this and is the
    // **largest of the four**. That is the number a layer wants when it wants
    // one number: its use is an outward hug, and a hug has to clear the
    // biggest cut or it crosses the curve somewhere. A layer that needs one
    // particular corner reads that corner by name.
    //
    //     property int clientRadius: 0        // set by the compositor
    //     radius: clientRadius + 2            // hug it from outside
    //
    //     property int clientRadiusTopLeft: 0 // or one corner, by name
    //
    // **That split is not arbitrary; it falls out of who drew the pixels.**
    // The client's are the application's, so the compositor masks them with a
    // fragment program — see `pass.rs`. A layer's are Qt's, and Qt rounds a
    // rectangle with one property; a GPU pass to do what `Rectangle.radius`
    // does for free would be absurd. So the compositor rounds the client, QML
    // rounds itself, and the only thing that crosses the seam is the number. A
    // style wanting a rounded border around a *square* client declares no
    // `client.radius` and sets its own `radius` — and pays for no pass, which
    // is the point.
    property ClientTreatment client: ClientTreatment {}

    // The Layer children, in declaration order. Read by the compositor.
    //
    // A `list<Item>` and the default property, so layers are written as plain
    // children. Note that items assigned to a list property are *not* parented
    // — `style.children` stays empty — which is correct for a manifest, and is
    // why `showOneLayer` has to parent rather than merely show.
    default property list<Item> layers

    // Which of the layers above this instance is drawing. -1 is the manifest.
    //
    // Set by the compositor at creation, through `createWithInitialProperties`,
    // so it is already right when `Component.onCompleted` runs. An inline layer
    // has no file of its own, so its scene *is* this file loaded again with
    // this property pointing at one child.
    property int layerIndex: -1

    // What the compositor tells a frame about the window it belongs to.
    //
    // Declared here so an inline layer can bind to them — `Frame.qml` in a
    // bundle declares the ones it uses for the same reason, since a delegated
    // layer is its own scene with no parent to read them off. `Decoration::tell`
    // writes all of these on every layer of a style, whichever way it was
    // written.
    property string title: ""
    property bool focused: false
    property bool pointerInside: false
    property int contentWidth: 0
    property int contentHeight: 0

    // The window's application id, as `sol.windows()` and a rule's `app_id`
    // read it (an X11 window's class), and empty while its application has
    // not arrived: data only, written when it changes. A bar shows the
    // application's icon by it, `image://solium/icon/<appId>?size=16`.
    // `decoration::tests::a_layer_is_told_the_app_id_and_told_again_when_it_changes`.
    property string appId: ""

    // The focused text field's caret, when this pane's window has it, in the
    // pane's own space: `{ valid, x, y, width, height }`, written in place as
    // the caret moves and with `valid: false` when the field goes. A layer
    // drawing at the caret is drawn with its window, so whatever the window
    // is doing -- moving, scaling, fading -- the drawing does too.
    // `decoration::tests::a_layer_is_told_the_caret_and_told_again_when_it_goes`.
    property var caret: ({ valid: false, x: 0, y: 0, width: 0, height: 0 })

    // Whatever the configuration hands every pane with
    // `sol.pane_values{ key = value }`, as one object: a general channel from
    // Lua to the QML that draws, so a setting the configuration reads reaches
    // the layer that draws by it, and the compositor never knows what it is.
    // `decoration::tests::a_layer_is_told_the_configurations_values_and_told_again_when_they_change`.
    property var values: ({})

    // The same, for this window alone: whatever the configuration handed it
    // with `sol.frame(id, { key = value })`, its opacity for one. Merged by
    // key, and gone with the window (#417).
    // `decoration::tests::a_layer_is_told_its_windows_own_values`.
    property var windowValues: ({})

    // The window this frame belongs to: its id, as `sol.windows()` gives it
    // and `sol.on("frame")` hears it, its process (-1 when it cannot be
    // told), and its state, each written when it changes (#417). `floating`
    // is a window no layout holds in a tile, and `tiled` one drawn in its tile
    // now, neither maximised nor fullscreen over it (#234): bind a look to
    // them, with a `Behavior`, and one style is several with no frame built
    // again. `keptAbove` is one kept above the
    // others with `sol.keep_above` (#424).
    // `decoration::tests::a_layer_is_told_its_window_and_its_state_and_told_again_when_it_changes`.
    property int windowId: 0
    property int pid: -1
    property bool maximized: false
    property bool fullscreen: false
    property bool floating: false
    property bool tiled: false
    property bool minimized: false
    property bool keptAbove: false

    // Where the window's own rectangle is inside this scene.
    //
    // A layer is laid out on its **canvas** — the pane's outer rect grown by
    // the `bleed` that layer declared — so `anchors.fill: parent` covers the
    // canvas and not the window. These four say where the window is within it:
    // its top-left corner is at (bleedLeft, bleedTop), and it is paneWidth by
    // paneHeight. A border straddling the window's top edge is drawn around
    // `y: bleedTop`; the strip above that is over whatever is behind the
    // window.
    //
    // `bleedLeft` and `bleedTop` are written once, at build, because a declared
    // bleed never changes. The two sizes are written whenever the window is
    // resized. All four are zero for a layer that declared no bleed, which is
    // why content written against them is also correct without one.
    //
    // Two of the four sides and not four, deliberately: `bleedRight` is
    // `width - bleedLeft - paneWidth` and `bleedBottom` is its twin, and a
    // second spelling of a number QML can already work out is a second thing to
    // keep in step.
    property int bleedLeft: 0
    property int bleedTop: 0
    property int paneWidth: 0
    property int paneHeight: 0

    // And the two that go the other way: what a button under the pointer says
    // about itself, and what it asked for. The compositor reads `onButton` and
    // *takes* `action`, clearing it — see `Decoration::take_action`. Anything
    // else, with data, goes to Lua with `Solium.send(name, data)`, which a
    // configuration hears as `sol.on("frame", id, name, data)` (#417).
    property bool onButton: false
    property string action: ""

    // The `dormant` of the inline layer this scene draws, at the root where
    // the compositor reads it: while it is true the layer is not drawn, and in
    // software keeps no image (`Layer.qml`). False in a manifest, which draws
    // nothing.
    // `decoration::tests::a_dormant_layer_draws_nothing_and_holds_no_buffer`.
    readonly property bool dormant: style.layerIndex >= 0
        && style.layerIndex < style.layers.length
        && style.layers[style.layerIndex].dormant === true

    // The `layerOpacity` of the inline layer this scene draws, at the root
    // where the compositor reads it: how opaque it draws the layer's
    // picture, applied as it composites it, so a fade by it draws no new
    // picture (`Layer.qml`). 1 in a manifest.
    // `decoration::tests::a_layers_opacity_is_its_roots_and_one_when_it_has_none`.
    readonly property real layerOpacity: style.layerIndex >= 0
        && style.layerIndex < style.layers.length
        && typeof style.layers[style.layerIndex].layerOpacity === "number"
        ? style.layers[style.layerIndex].layerOpacity : 1

    // The `growTop` of the inline layer this scene draws, at the root where
    // the compositor reads it: how much more than `insets.top` the window's
    // frame takes at the top (`Layer.qml`). 0 in a manifest.
    // `state::tests::real_client::reflow_on_close::frames::a_floating_windows_frame_grows_and_its_client_moves_down_at_its_size`.
    readonly property real growTop: style.layerIndex >= 0
        && style.layerIndex < style.layers.length
        && typeof style.layers[style.layerIndex].growTop === "number"
        ? style.layers[style.layerIndex].growTop : 0

    // The `resizeHz` of the inline layer this scene draws, at the root where
    // the compositor reads it: how often, at most, it draws the layer again
    // for a new size while the window's size keeps changing (`Layer.qml`).
    // 0, every size, in a manifest.
    // `decoration::tests::a_layer_is_drawn_again_for_a_new_size_at_most_resize_hz_times_a_second`.
    readonly property real resizeHz: style.layerIndex >= 0
        && style.layerIndex < style.layers.length
        && typeof style.layers[style.layerIndex].resizeHz === "number"
        ? style.layers[style.layerIndex].resizeHz : 0

    Component.onCompleted: style.showOneLayer()
    onLayerIndexChanged: style.showOneLayer()

    // Put the one layer this scene was built for into the scene graph.
    //
    // **Driven from here, down.** The obvious spelling is a `visible:` binding
    // on `Layer` asking its parent which index it is, and it is a measured
    // no-op: an item assigned to a `list<Item>` gets a QObject parent and not a
    // visual one, and QML's `parent` is `parentItem()` — so `parent` is null
    // for every layer in here, the binding is always true, and every inline
    // layer would draw its siblings. Measured on these very types: `layers` 3,
    // `children` 0.
    //
    // Which is also why this *parents*, and does not only set `visible`.
    // Nothing in `layers` is in the scene graph until something puts it there,
    // so hiding two of three and parenting none draws nothing at all. Both
    // halves are measured, each as its own control over
    // `every_layer_is_its_own_scene_and_draws_only_itself`:
    //
    //   hidden, never parented   ->  every layer reads transparent
    //   parented, never hidden   ->  every layer shows all three
    //
    // `visible = false` is what hides a sibling once it is parented; the
    // `parent = null` beside it is not the mechanism and is measured not to be
    // — with everything parented and hidden by `visible` alone the pictures are
    // right. It is there so a layer this scene will never draw is out of the
    // scene graph rather than merely invisible inside it.
    //
    // Anchored to fill, so `anchors.fill: parent` inside a layer resolves to
    // the canvas the compositor sized this scene to.
    function showOneLayer() {
        // A manifest. `style::load` builds one at 1x1, reads what it declares
        // and drops it, so there is nothing to put on screen and nothing here
        // should touch the layers it is about to be asked about.
        if (style.layerIndex < 0) {
            return;
        }
        for (let i = 0; i < style.layers.length; ++i) {
            const layer = style.layers[i];
            if (i !== style.layerIndex) {
                layer.visible = false;
                layer.parent = null;
                continue;
            }
            layer.visible = true;
            layer.parent = style;
            layer.anchors.fill = style;
        }
    }
}
