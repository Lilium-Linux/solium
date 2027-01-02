// An item that is a window.
//
// A dock's icon, a player in the bar, a tile of a launcher: whatever the scene
// draws in this item, and the window it opens as, are one thing. There is
// never the item and the window both, and never one drawn over the other as
// it goes: while the card is on its way the window is drawn nowhere but in it,
// and in the frame the card has come to where the window is, the window is
// there and the card is not (`Thumbnail.instead`).
//
//     Row {
//         WindowCard {
//             id: card
//             width: 48; height: 48; radius: 12
//             window: model.id
//             Image { anchors.fill: parent; source: model.icon
//                     opacity: 1 - card.progress * 3 }
//         }
//     }
//
// It follows the window: put away by anything, a key, its own button, the
// application itself, the window comes back into the item; shown again, it
// goes out of it. And it is held: pulled out it grows under the hand, let go
// it flies on as fast as the hand was going, and it can be caught on its way.
// Where it is and how large is a spring's alone, from wherever it is and
// however fast it goes, so there is no timing to agree on with anything, and
// turning back half way is no other case.
//
// What is in it is laid out by the card for the size it has in this frame.
// `progress` is how much of it is the window, `stage` which of its stops it is
// at (below), `spread` how much of the window's size it has, and all of them
// go with the hand.
//
// Something that is in both, as the cover of a track is in a player's window
// and in the item that controls it, can hold the two together. `pin` is its
// picture: it is found in the window, and the window is laid in the card so
// that the two are in one place in every frame. Drawn at `pinned`, it is never
// gone and never there twice, and the window opens round it and closes round
// it:
//
//     WindowCard {
//         id: card
//         pin: cover.source; pinAt: Qt.rect(4, 4, 28, 28)
//         Image { id: cover; x: card.pinned.x; y: card.pinned.y
//                 width: card.pinned.width; height: width; source: … }
//     }

import QtQuick
import Solium

Item {
    id: card

    // The window's `id`; 0 while there is none, and the item is an item.
    property int window: 0
    // Its corners as an item, and as the window.
    property real radius: 0
    property real windowRadius: 0
    // Places it also stops at between the two, from the item on, each a
    // `{ x, y, width, height, radius }` in the scene: a player the bar's
    // widget opens as before it is the application's window.
    property var stops: []
    // What is under the content, and what is under the window where it is
    // see-through: an effect, as `Solium.material` takes one. Give it the one
    // the windows have behind them, and nothing changes as the card lets go.
    property color color: "transparent"
    property var material: undefined
    // What is in the item and in the window both: its picture, and where the
    // item has it in the card, as it is laid out for the size it has now.
    // `pinTo` is where the window has it, in the window's own pixels: found
    // there when it is not given, and of several the smallest, which is the
    // nearest to an item. While there is none, `pinFound` is false, the middle
    // of the window goes to where the item has it, and the picture has to be
    // shown over that as it arrives.
    property url pin: ""
    property rect pinAt: Qt.rect(0, 0, 0, 0)
    property rect pinTo: _spot
    readonly property bool pinFound: pinTo.width > 0
    readonly property rect pinned: _pinned()
    // Where the whole window is laid in the card; what is past the card is cut
    // off. In its own shape over all of it, or as the pin has it. All of the
    // card by the time `spread` is 1.
    property rect view: _view()
    // The corners of its picture where they are not the card's.
    property real viewRadius: 0
    // How much of the window's picture there is on its way: none of it in the
    // item, all of it soon after it has left.
    property real shown: Math.min(1, spread * 4)

    // The springs, a mass of 1: out of the item, and back into it. They
    // arrive without passing their end.
    property real stiffness: 190
    property real backStiffness: 230
    // How far a hand pulls it from one stop to the next; 0, and it is not to
    // be pulled. Whether a tap opens it.
    property real pull: 240
    property bool tapOpens: true
    // Whether it is laid over the rest of the scene on its way, out of
    // whatever clips it where it rests: the scene itself, when not given.
    property Item over: null

    // What is drawn in it, and where it is.
    default property alias content: inside.data
    readonly property alias body: body
    readonly property alias picture: picture
    readonly property real progress: Math.max(0, Math.min(1, _along - stops.length))
    readonly property real stage: Math.max(0, Math.min(_last, _along))
    // How much it has of the window's size, past that of the item and of every
    // stop: what it shows by this goes with what is seen of it, whichever way
    // it came and wherever it turned back.
    readonly property real spread: {
        var p = picture.place, w = card.width, h = card.height;
        for (var i = 0; i < stops.length; ++i) { w = Math.max(w, stops[i].width); h = Math.max(h, stops[i].height); }
        if (p.width <= 0 || _along <= 0) return 0;
        if (away) return 1;
        var across = p.width - w, down = p.height - h;
        var part = across >= Math.min(64, down) ? (body.width - w) / Math.max(1, across) : (body.height - h) / Math.max(1, down);
        return Math.max(0, Math.min(1, part));
    }
    // On its way or in a hand; and whether it is the window, and nothing of
    // it is here.
    property bool moving: false
    property bool held: false
    readonly property bool away: _last > stops.length && _to === _last && !moving && !held

    // A press that was no pull, whether or not there is a window; and the
    // card is come to a stop, `stage` with it.
    signal tapped
    signal arrived

    // To a stop: 0 the item, `stops.length + 1` the window.
    function go(stop) {
        stop = Math.max(0, Math.min(_end(), stop));
        if (_usable && row) {
            if (stop === _end() && row.minimized) Solium.send("windows.focus", { id: window });
            if (stop !== _end() && !row.minimized) Solium.send("windows.minimize", { id: window });
        }
        _go(stop);
    }
    function open() { go(_end()); }
    function close() { go(0); }

    readonly property var row: { Windows.count; return window > 0 ? Windows.get(window) : null; }
    // Whether the window is one it can be: there, drawn, and on this monitor.
    readonly property bool _usable: !!row && row.valid && row.state !== "closing"
                                    && row.monitor === Solium.monitor.name && picture.shown
    readonly property bool _out: !!row && row.valid && !row.minimized
    readonly property int _last: _end()
    // Asked and not read where a change of `_usable` is being answered, which
    // `_last` may not have heard of yet.
    function _end() { return stops.length + (_usable ? 1 : 0); }
    property int _to: 0
    property bool _begun: false
    property Item _scene: null

    // ---- what it follows -------------------------------------------------------
    on_OutChanged: _follow()
    on_UsableChanged: _follow()
    onStopsChanged: if (!moving && !held && !away) _rest()
    onWidthChanged: if (!moving && !held && !away) _rest()
    onHeightChanged: if (!moving && !held && !away) _rest()
    onRadiusChanged: if (!moving && !held && !away) _rest()
    Component.onCompleted: {
        var top = card;
        while (top.parent) top = top.parent;
        _scene = top;
        _rest();
    }
    function _follow() {
        if (!_usable) {
            // Nothing to be: the item, from wherever it is.
            _begun = false;
            if (_to > stops.length) { if (moving || held) { held = false; _go(0); } else { _to = 0; _rest(); } }
            return;
        }
        if (!_begun) {
            // One that has only just been opened comes out of the item; one
            // that was there before the item was is simply there.
            _begun = true;
            if (_out && row.state === "loading") _go(_end());
            else if (!moving && !held) { _to = _out ? _end() : Math.min(_to, stops.length); _rest(); }
            return;
        }
        if (held) return;
        if (_out && _to !== _end()) _go(_end());
        else if (!_out && _to === _end()) _go(0);
    }

    // ---- what is in both --------------------------------------------------------
    // Where it was last found. One that is not found at the moment, as in a
    // window that has not drawn the track that plays now, is still looked for
    // where it was: an application has one place for it. And it is not changed
    // for another on the way.
    property rect _spot: Qt.rect(0, 0, 0, 0)
    property string _spotOf: ""
    onPinChanged: _look()
    onMovingChanged: _look()
    onHeldChanged: _look()
    function _look() {
        if (moving || held) return;
        var of = window + " " + picture.place.width + "x" + picture.place.height, all = picture.found;
        if (pin.toString() === "" || (_spotOf !== of && all.length === 0)) { _spot = Qt.rect(0, 0, 0, 0); _spotOf = of; return; }
        if (all.length === 0) return;
        var least = all[0];
        for (var i = 1; i < all.length; ++i) if (all[i].width < least.width) least = all[i];
        _spot = least; _spotOf = of;
    }
    // In the window: where it is, or the middle of it.
    function _there() {
        if (pinFound) return pinTo;
        var p = picture.place, side = Math.min(p.width, p.height);
        return Qt.rect((p.width - side) / 2, (p.height - side) / 2, side, side);
    }
    function _pinned() {
        var p = picture.place, t = spread * spread * (3 - 2 * spread), to = _there();
        if (t <= 0 || p.width <= 0) return pinAt;
        // The same share of the card that it is of the window, at its size
        // there: so the window is not made small, it is closed.
        var x = pinAt.x + (to.x * body.width / p.width - pinAt.x) * t;
        var y = pinAt.y + (to.y * body.height / p.height - pinAt.y) * t;
        var w = pinAt.width + (to.width - pinAt.width) * t, z = w / to.width;
        // And no further from an edge of the card than it is from that edge of
        // the window: the window covers the card as long as it is there.
        var held = Math.min(1, spread * 6);
        function within(at, from, whole, over) {
            var least = over - (whole - from) * z, most = from * z;
            return least > most ? at : at + (Math.max(least, Math.min(most, at)) - at) * held;
        }
        return Qt.rect(within(x, to.x, p.width, body.width), within(y, to.y, p.height, body.height), w, w);
    }
    function _view() {
        var p = picture.place;
        if (p.width <= 0) return Qt.rect(0, 0, body.width, body.height);
        if (pinAt.width <= 0) {
            var over = Math.max(body.width / p.width, body.height / p.height);
            return Qt.rect((body.width - p.width * over) / 2, 0, p.width * over, p.height * over);
        }
        var to = _there(), z = pinned.width / to.width;
        return Qt.rect(pinned.x - to.x * z, pinned.y - to.y * z, p.width * z, p.height * z);
    }

    // ---- the springs ------------------------------------------------------------
    // The middle of it, its size, its corners, and the stop it is at.
    readonly property var _x: ({ x: 0, v: 0 })
    readonly property var _y: ({ x: 0, v: 0 })
    readonly property var _w: ({ x: 0, v: 0 })
    readonly property var _h: ({ x: 0, v: 0 })
    readonly property var _r: ({ x: 0, v: 0 })
    readonly property var _s: ({ x: 0, v: 0 })
    property real _along: 0

    function _at(stop) {
        if (stop > stops.length) {
            var p = picture.place;
            return { x: p.x, y: p.y, width: p.width, height: p.height, radius: windowRadius };
        }
        if (stop > 0) return stops[stop - 1];
        var o = _scene ? card.mapToItem(_scene, 0, 0) : Qt.point(0, 0);
        return { x: o.x, y: o.y, width: card.width, height: card.height, radius: card.radius };
    }
    function _set(spring, x) { spring.x = x; spring.v = 0; }
    function _rest() {
        var t = _at(_to);
        _set(_x, t.x + t.width / 2); _set(_y, t.y + t.height / 2);
        _set(_w, t.width); _set(_h, t.height); _set(_r, t.radius); _set(_s, _to);
        _show();
    }
    function _show() {
        _along = _s.x;
        body.width = Math.max(1, _w.x); body.height = Math.max(1, _h.x);
        body.radius = Math.max(0, Math.min(_r.x, body.width / 2, body.height / 2));
        if (body.loose) { body.x = _x.x - body.width / 2; body.y = _y.x - body.height / 2; }
        else { body.x = 0; body.y = 0; }
    }
    function _go(stop) {
        if (!moving && !held) _rest();
        _to = stop;
        moving = true;
        _show();
    }
    // One step of `h` towards `to`. Critically damped, and never so fast that
    // it would pass its end.
    function _pull(spring, to, k, h, crawl) {
        var w = Math.sqrt(k), gap = to - spring.x;
        if (gap * spring.v > 0 && Math.abs(spring.v) > w * Math.abs(gap)) spring.v = w * gap;
        var b = spring.v - w * gap, e = Math.exp(-w * h);
        spring.x = to + (b * h - gap) * e;
        spring.v = (b - w * (b * h - gap)) * e;
        // A spring alone is never quite there: the last of the way is at a
        // pace of its own, too slow to be seen.
        var left = to - spring.x, step = crawl * h;
        spring.x = Math.abs(left) <= step ? to : spring.x + (left > 0 ? step : -step);
    }
    // The compositor's clock, in seconds: an animation runs on it, where a
    // `FrameAnimation`'s `frameTime` is measured by the wall's.
    property real _clock: 0
    property real _was: 0
    NumberAnimation on _clock {
        running: card.moving || card.held
        from: 0; to: 86400; duration: 86400000
        onRunningChanged: card._was = 0
    }
    on_ClockChanged: _step()
    function _step() {
        // The first frame of a flight is where it starts. A frame that
        // came late moves it by no more than it would have been seen to.
        var h = Math.max(0, Math.min(0.05, _clock - _was));
        _was = _clock;
        if (h === 0 || !(moving || held)) return;
        if (card.held) { card._carry(h); return; }
        var t = card._at(card._to), k = card._to === card._last && card._usable ? card.stiffness : card.backStiffness;
        card._pull(card._x, t.x + t.width / 2, k, h, 4);
        card._pull(card._y, t.y + t.height / 2, k, h, 4);
        card._pull(card._w, t.width, k, h, 4);
        card._pull(card._h, t.height, k, h, 4);
        card._pull(card._r, t.radius, k, h, 4);
        card._pull(card._s, card._to, k, h, 0.01);
        var far = Math.max(Math.abs(card._x.x - t.x - t.width / 2), Math.abs(card._y.x - t.y - t.height / 2),
                           Math.abs(card._w.x - t.width), Math.abs(card._h.x - t.height));
        if (far < 0.02 && Math.abs(card._s.x - card._to) < 0.002) {
            card.moving = false;
            card._rest();
            card.arrived();
            return;
        }
        card._show();
    }

    // ---- in a hand -----------------------------------------------------------------
    property point _hand
    property point _took
    property point _share
    property real _from: 0
    // Take it at `x`, `y` of the scene, carry it there, and let it go with the
    // speed the hand had, in pixels a second. A scene that hears the hand
    // itself calls these; the card's own area does.
    function take(x, y) {
        if (away) _rest();
        if (!moving) _rest();
        _hand = Qt.point(x, y); _took = _hand;
        _share = Qt.point((x - _x.x) / Math.max(1, _w.x), (y - _y.x) / Math.max(1, _h.x));
        _from = _s.x;
        moving = false; held = true;
        _show();
    }
    function carry(x, y) { _hand = Qt.point(x, y); }
    function release(vx, vy) {
        if (!held) return;
        held = false; moving = true;
        _x.v = vx; _y.v = vy;
        // To the stop it would come to rest nearest.
        var along = _way(), on = _s.x + (vx * along.x + vy * along.y) * 0.15 / Math.max(1, pull);
        go(Math.round(on));
    }
    // Which way is out: from the item to the furthest it goes.
    function _way() {
        var a = _at(0), b = _at(_last);
        var x = b.x + b.width / 2 - a.x - a.width / 2, y = b.y + b.height / 2 - a.y - a.height / 2;
        var l = Math.hypot(x, y);
        return l < 1 ? { x: 0, y: 1 } : { x: x / l, y: y / l };
    }
    function _carry(h) {
        var along = _way();
        var s = _from + ((_hand.x - _took.x) * along.x + (_hand.y - _took.y) * along.y) / Math.max(1, pull);
        s = Math.max(0, Math.min(_last, s));
        var i = Math.min(Math.floor(s), Math.max(0, _last - 1)), f = s - i;
        var a = _at(i), b = _at(Math.min(_last, i + 1));
        var k = 1600;
        _pull(_w, a.width + (b.width - a.width) * f, k, h, 0);
        _pull(_h, a.height + (b.height - a.height) * f, k, h, 0);
        _pull(_r, a.radius + (b.radius - a.radius) * f, k, h, 0);
        _pull(_s, s, k, h, 0);
        // What was taken stays under the hand.
        _x.x = _hand.x - _share.x * _w.x; _y.x = _hand.y - _share.y * _h.x;
        _show();
    }

    // ---- the card --------------------------------------------------------------------
    Item {
        id: body
        property real radius: 0
        // Resting as the item it is in its place there, and goes with it;
        // otherwise it is over the scene.
        readonly property bool loose: card._scene !== null && (card.moving || card.held || card._to > 0)
        parent: loose ? (card.over || card._scene) : card
        z: loose ? 1000 : 0
        visible: !card.away
        onLooseChanged: card._show()

        // The picture is in its paper and not beside it: a thumbnail knows how
        // opaque the card is that it is in, and nothing of the desktop shows
        // through the two while the one fades over the other.
        Rectangle {
            anchors.fill: parent
            radius: body.radius
            color: card.color
            Thumbnail {
                id: picture
                // What of the window is in the card; and not in the pixel the
                // card's own edge is smoothed in while there is paper to see,
                // where it would be seen past it.
                readonly property real rim: Math.min(1, 4 * (1 - card.shown))
                readonly property real x0: Math.max(rim, card.view.x)
                readonly property real y0: Math.max(rim, card.view.y)
                readonly property real x1: Math.min(body.width - rim, card.view.x + card.view.width)
                readonly property real y1: Math.min(body.height - rim, card.view.y + card.view.height)
                readonly property real zoom: card.view.width / Math.max(1, place.width)
                x: x0; y: y0; width: Math.max(1, x1 - x0); height: Math.max(1, y1 - y0)
                source: zoom > 0 && place.width > 0
                    ? Qt.rect((x0 - card.view.x) / zoom, (y0 - card.view.y) / zoom, width / zoom, height / zoom)
                    : Qt.rect(0, 0, 0, 0)
                find: card.pin
                onFoundChanged: card._look()
                onSourceWidthChanged: card._look()
                onSourceHeightChanged: card._look()
                window: card.window
                // The window is this from the first frame on, however little of
                // it is to be seen yet: with no picture it would be where it was.
                visible: card.moving || card.held
                opacity: Math.max(0.004, card.shown)
                instead: true
                // A window that is see-through has the card's paper under it
                // for as long as there is any, and then what it has as itself.
                color: card.color
                // A corner of it that is in the card's own is as round.
                function corner(across, down) { return across < body.radius && down < body.radius ? Math.max(0, body.radius - rim) : card.viewRadius; }
                Solium.radius: [corner(x0, y0), corner(body.width - x1, y0),
                                corner(body.width - x1, body.height - y1), corner(x0, body.height - y1)]
                Solium.material: card.material
            }
        }
        MouseArea {
            id: hand
            anchors.fill: parent
            preventStealing: true
            property point from
            property bool pulled: false
            property real vx: 0
            property real vy: 0
            property point last
            property real when: 0
            function at(m) { return mapToItem(body.parent === card ? card._scene : body.parent, m.x, m.y); }
            onPressed: m => {
                from = at(m); last = from; when = Date.now(); vx = 0; vy = 0;
                // Caught on its way, it is in the hand from the press on.
                pulled = card.moving && card.pull > 0;
                if (pulled) card.take(from.x, from.y);
            }
            onPositionChanged: m => {
                var p = at(m), now = Date.now();
                if (!pulled && card.pull > 0 && card._last > 0 && Math.hypot(p.x - from.x, p.y - from.y) > 6) {
                    pulled = true;
                    card.take(from.x, from.y);
                }
                if (now > when) {
                    var share = Math.min(1, (now - when) / 40);
                    vx += ((p.x - last.x) * 1000 / (now - when) - vx) * share;
                    vy += ((p.y - last.y) * 1000 / (now - when) - vy) * share;
                    last = p; when = now;
                }
                if (pulled) card.carry(p.x, p.y);
            }
            onReleased: {
                if (pulled) { var still = Date.now() - when > 80; card.release(still ? 0 : vx, still ? 0 : vy); return; }
                card.tapped();
                if (card.tapOpens && card._last > 0) card.go(card._to === card._last ? 0 : card._last);
            }
            onCanceled: if (pulled) card.release(0, 0)
        }
        Item { id: inside; anchors.fill: parent }
    }
}
