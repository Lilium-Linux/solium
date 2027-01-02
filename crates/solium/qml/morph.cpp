#include <QtCore/QString>

#include "morph.h"

#include "attached.h"
#include "host.h"
#include "region.h"
#include "rounded.h"

#include <QtCore/QHash>
#include <QtGui/QColor>
#include <QtGui/QOpenGLContext>
#include <QtGui/QOpenGLFunctions>
#include <QtQml/QQmlComponent>
#include <QtQml/QQmlEngine>
#include <QtQml/qqml.h>
#include <QtQuick/QQuickWindow>
#include <QtQuick/QSGRenderNode>
#include <QtQuick/QSGTextureProvider>

#include <algorithm>
#include <array>
#include <cmath>

/* The flight in one scene. The `ShaderEffectSource` is the end's picture,
 * live at the end's own size, and what leaves the end out of its own place;
 * it is drawn by hand where there is GL, cut to the box's corners
 * (`PictureNode`), and by Qt where there is none, cut to the box's edges. */
static const char *const kShot = R"(
import QtQuick
Item {
    property Item end: null
    property bool hides: false
    property bool byHand: false
    property real share: 0
    property rect lies
    enabled: false
    visible: false
    Rectangle { objectName: "card"; anchors.fill: parent; color: "transparent" }
    Item {
        anchors.fill: parent
        clip: true
        ShaderEffectSource {
            objectName: "picture"
            x: parent.parent.lies.x
            y: parent.parent.lies.y
            width: parent.parent.lies.width
            height: parent.parent.lies.height
            sourceItem: parent.parent.end
            hideSource: parent.parent.hides
            live: parent.parent.visible
            smooth: true
            mipmap: true
            opacity: parent.parent.byHand ? 0 : parent.parent.share
        }
    }
}
)";

namespace {

/* Where a thing is, on its monitor. */
struct Box
{
    QPointF centre;
    double width = 0.0, height = 0.0;
    /* Degrees, clockwise. */
    double turn = 0.0;
    double radii[4] = {0.0, 0.0, 0.0, 0.0};
    /* `Solium.smoothing`, how far those corners ease into the sides. */
    double smoothing = 0.0;
    /* What a `Rectangle` is filled with, premultiplied; clear for an item
     * that is none. */
    double fill[4] = {0.0, 0.0, 0.0, 0.0};
    double opacity = 1.0;
};

double mix(double from, double to, double way)
{
    return from + (to - from) * way;
}

Box between(const Box &from, const Box &to, double way)
{
    const double share = std::clamp(way, 0.0, 1.0);
    Box at;
    at.centre = from.centre + (to.centre - from.centre) * way;
    at.width = std::max(0.0, mix(from.width, to.width, way));
    at.height = std::max(0.0, mix(from.height, to.height, way));
    /* The shorter way round. */
    at.turn = from.turn + std::remainder(to.turn - from.turn, 360.0) * way;
    for (int corner = 0; corner < 4; ++corner) {
        at.radii[corner] = std::max(0.0, mix(from.radii[corner], to.radii[corner], way));
        at.fill[corner] = mix(from.fill[corner], to.fill[corner], share);
    }
    at.opacity = mix(from.opacity, to.opacity, share);
    at.smoothing = mix(from.smoothing, to.smoothing, share);
    return at;
}

/* How far a flight moves anything, in pixels. */
double span_of(const Box &from, const Box &to)
{
    const QPointF moved = to.centre - from.centre;
    return std::hypot(moved.x(), moved.y()) + std::abs(to.width - from.width)
        + std::abs(to.height - from.height);
}

/* A flight is over when it is this near, in pixels, and this slow, in pixels
 * a second: less than an eye or a pixel can tell. */
constexpr double kNear = 0.1;
constexpr double kSlow = 10.0;
/* And when it has gone on for this many seconds, whatever its spring does: one
 * with no damping never rests, and would keep the desktop awake for good.
 * `qml::morph::tests::a_thing_on_a_spring_that_never_rests_lands`. */
constexpr double kLongest = 10.0;

SoliumQmlSpring g_spring = nullptr;
quint64 g_activations = 0;
/* How many flights there are. */
int g_flying = 0;

/* The end's picture, cut to the flight's corners, in Qt's GL context. */
class PictureNode : public QSGRenderNode
{
public:
    explicit PictureNode(QQuickWindow *window) : m_window(window) { setFlag(UsePreprocess); }

    SoliumRounded rounded;
    QPointer<QSGTextureProvider> provider;

    void preprocess() override
    {
        /* The end as it is this frame, drawn before the scene is. */
        if (provider != nullptr) {
            if (auto *live = qobject_cast<QSGDynamicTexture *>(provider->texture())) {
                live->updateTexture();
            }
        }
    }
    StateFlags changedStates() const override
    {
        return BlendState | DepthState | StencilState | ScissorState | CullState | ColorState;
    }
    RenderingFlags flags() const override { return BoundedRectRendering; }
    QRectF rect() const override { return QRectF(QPointF(0.0, 0.0), rounded.size); }

    void render(const RenderState *state) override
    {
        QSGTexture *texture = provider != nullptr ? provider->texture() : nullptr;
        QOpenGLContext *context = QOpenGLContext::currentContext();
        if (texture == nullptr || context == nullptr) {
            return;
        }
        const auto *held = texture->nativeInterface<QNativeInterface::QSGOpenGLTexture>();
        if (held == nullptr || held->nativeTexture() == 0) {
            return;
        }
        SoliumRounded drawn = rounded;
        drawn.texture = held->nativeTexture();
        drawn.part = texture->normalizedTextureSubRect();
        drawn.opacity *= inheritedOpacity();
        QOpenGLFunctions *gl = context->functions();
        gl->glBindTexture(GL_TEXTURE_2D, drawn.texture);
        gl->glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER,
                            texture->hasMipmaps() ? GL_LINEAR_MIPMAP_LINEAR : GL_LINEAR);
        gl->glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
        gl->glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
        gl->glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
        const QRect inside = state->scissorRect();
        const int stencil = state->stencilValue();
        solium_rounded_draw(drawn, *state->projectionMatrix(), *matrix(),
                            state->scissorEnabled() ? &inside : nullptr,
                            state->stencilEnabled() ? &stencil : nullptr,
                            m_window->effectiveDevicePixelRatio(), context);
    }

private:
    QQuickWindow *m_window;
};

class PictureItem : public QQuickItem
{
public:
    explicit PictureItem(QQuickItem *parent) : QQuickItem(parent)
    {
        setObjectName(QStringLiteral("byHand"));
        setFlag(ItemHasContents);
    }
    SoliumRounded rounded;
    QPointer<QQuickItem> source;

protected:
    QSGNode *updatePaintNode(QSGNode *node, UpdatePaintNodeData *) override
    {
        auto *picture = static_cast<PictureNode *>(node);
        if (source == nullptr || rounded.opacity <= 0.0 || rounded.size.isEmpty()) {
            delete picture;
            return nullptr;
        }
        if (picture == nullptr) {
            picture = new PictureNode(window());
        }
        picture->provider = source->textureProvider();
        picture->rounded = rounded;
        picture->markDirty(QSGNode::DirtyMaterial);
        return picture;
    }
};

/* The flight's item in the end's scene, or null, said once, when it cannot
 * be made. */
QQuickItem *shot_in(QQuickItem *end)
{
    QQmlEngine *engine = qmlEngine(end);
    QQuickWindow *window = end->window();
    if (engine == nullptr || window == nullptr) {
        return nullptr;
    }
    static QHash<QQmlEngine *, QQmlComponent *> made;
    QQmlComponent *component = made.value(engine);
    if (component == nullptr) {
        component = new QQmlComponent(engine, engine);
        /* A local file's name, which there need be none of: what it imports is
         * then there at once, and not when a loader comes to it. */
        component->setData(kShot, QUrl(QStringLiteral("file:///solium/Morph.qml")));
        made.insert(engine, component);
        QObject::connect(engine, &QObject::destroyed, [engine] { made.remove(engine); });
    }
    auto *shot = qobject_cast<QQuickItem *>(component->create());
    if (shot == nullptr) {
        static bool warned = false;
        if (!warned) {
            warned = true;
            qWarning("a morph cannot be drawn: %s", qPrintable(component->errorString()));
        }
        return nullptr;
    }
    QQmlEngine::setObjectOwnership(shot, QQmlEngine::CppOwnership);
    shot->setParent(window->contentItem());
    shot->setParentItem(window->contentItem());
    shot->setProperty("end", QVariant::fromValue(end));
    if (solium_qml_by_gpu()) {
        shot->setProperty("byHand", true);
        auto *picture = new PictureItem(shot);
        picture->source = shot->findChild<QQuickItem *>(QStringLiteral("picture"));
    }
    return shot;
}

} // namespace

/* Every end there is and every thing that is at one. */
struct SoliumMorphs
{
    struct Thing
    {
        QPointer<SoliumMorph> at, from;
        bool flying = false;
        /* Where the spring was when it was last turned, its speed then, and
         * when that was; and where it is. */
        double began = 0.0, thrown = 0.0, since = 0.0;
        double way = 0.0, speed = 0.0;
        /* What it set out from, when that is no end: where another flight
         * was when it was sent elsewhere. */
        bool from_air = false;
        Box air;
        /* The flight this frame, for the ends' regions. */
        Box box;
    };

    QList<SoliumMorph *> ends;
    /* Every `Solium.morph` there is, with a name or without. */
    QList<SoliumMorph *> every;
    QHash<QString, Thing> things;
    /* The things that are a window now, or on their way to or from one: how
     * much of each is at the window, and whether it is on its way. */
    struct Window
    {
        double way = 0.0;
        bool flying = false;
    };
    QHash<QString, Window> windows;
    bool changed = false;

    static SoliumMorphs &all()
    {
        static SoliumMorphs morphs;
        return morphs;
    }

    static QString key(const SoliumMorph *end)
    {
        return (end->m_hosting->lock ? QLatin1Char('L') : QLatin1Char('S'))
            + end->m_hosting->monitor + QLatin1Char('\n') + end->m_name;
    }

    static bool placed(const SoliumMorph *end)
    {
        const QQuickItem *item = end != nullptr ? end->m_item.data() : nullptr;
        return item != nullptr && end->m_hosting != nullptr && !end->m_name.isEmpty()
            && !end->m_hosting->windowed && item->window() != nullptr;
    }

    void join(SoliumMorph *end)
    {
        if (!ends.contains(end)) {
            ends.append(end);
        }
        ask(end);
    }

    void leave(SoliumMorph *end)
    {
        ends.removeAll(end);
        changed = true;
    }

    /* Something of `end` changed: a frame is wanted to act on it. */
    void ask(SoliumMorph *end)
    {
        changed = true;
        if (end->m_hosting != nullptr) {
            solium_hosting_ask(end->m_hosting);
        }
    }

    static Box box_of(const SoliumMorph *end)
    {
        SoliumQmlRegion place{};
        QQuickItem *item = end->m_item;
        solium_region_place(item, &place);
        const auto corner = [&place](int at) {
            return QPointF(place.corners[2 * at], place.corners[2 * at + 1]);
        };
        Box box;
        const QPointF along = corner(1) - corner(0), down = corner(3) - corner(0);
        box.width = std::hypot(along.x(), along.y());
        box.height = std::hypot(down.x(), down.y());
        box.turn = box.width > 0.0 ? std::atan2(along.y(), along.x()) * 180.0 / M_PI : 0.0;
        box.centre = (corner(0) + corner(2)) / 2.0 + end->m_hosting->origin;
        solium_region_radii(item, box.radii);
        box.smoothing = solium_region_smoothing(item);
        const double zoom = item->width() > 0.0 ? box.width / item->width() : 1.0;
        const double most = std::min(box.width, box.height) / 2.0;
        for (double &radius : box.radii) {
            radius = std::min(radius * zoom, most);
        }
        if (item->inherits("QQuickRectangle")) {
            const QColor fill = item->property("color").value<QColor>();
            box.fill[0] = fill.redF() * fill.alphaF();
            box.fill[1] = fill.greenF() * fill.alphaF();
            box.fill[2] = fill.blueF() * fill.alphaF();
            box.fill[3] = fill.alphaF();
        }
        const QQuickItem *parent = item->parentItem();
        box.opacity = parent == nullptr || parent->isVisible() ? 1.0 : 0.0;
        for (const QQuickItem *each = item; each != nullptr; each = each->parentItem()) {
            box.opacity *= each->opacity();
        }
        return box;
    }

    /* The end the thing should be at: the one that became active last. */
    SoliumMorph *wanted(const QString &name) const
    {
        SoliumMorph *best = nullptr;
        for (SoliumMorph *end : ends) {
            if (end->m_active && placed(end) && key(end) == name
                && (best == nullptr || end->m_activated > best->m_activated)) {
                best = end;
            }
        }
        return best;
    }

    static void land(Thing &thing)
    {
        if (thing.flying) {
            --g_flying;
        }
        thing.flying = false;
        thing.from = nullptr;
        thing.way = 1.0;
        thing.speed = 0.0;
    }

    /* How fast a flight goes along the way to `goal` from where it is, when
     * it is sent there from the way it was on: what of its speed, in pixels a
     * second, is toward it.
     * `qml::morph::tests::a_thing_sent_on_to_a_third_keeps_its_speed`. */
    static double thrown_to(const Thing &thing, const SoliumMorph *goal)
    {
        if (!placed(thing.at) || (!thing.from_air && !placed(thing.from))) {
            return 0.0;
        }
        const Box from = thing.from_air ? thing.air : box_of(thing.from);
        const Box to = box_of(thing.at), next = box_of(goal);
        const auto along = [](const Box &start, const Box &end) {
            return std::array<double, 4>{end.centre.x() - start.centre.x(),
                                         end.centre.y() - start.centre.y(),
                                         end.width - start.width, end.height - start.height};
        };
        const auto was = along(from, to), is = along(thing.box, next);
        double toward = 0.0, length = 0.0;
        for (size_t each = 0; each < is.size(); ++each) {
            toward += was[each] * thing.speed * is[each];
            length += is[each] * is[each];
        }
        return toward / std::max(length, 1.0);
    }

    void send(Thing &thing, QPointer<SoliumMorph> goal, double now)
    {
        /* An end that changed in this frame has its size once it is laid out.
         * `qml::morph::tests::a_thing_goes_to_an_end_laid_out_as_it_sets_out`. */
        for (const QPointer<SoliumMorph> &end : {thing.at, goal}) {
            if (placed(end)) {
                solium_hosting_polish(end->m_hosting);
            }
        }
        const bool can = thing.at != nullptr && placed(thing.at) && goal != nullptr
            && thing.at->m_item->width() > 0.0 && goal->m_item->width() > 0.0
            && g_spring != nullptr;
        if (!can) {
            land(thing);
            thing.at = goal;
            return;
        }
        if (thing.flying && goal == thing.from && !thing.from_air) {
            /* Back where it came from, from where it is, as fast as it is
             * going. */
            std::swap(thing.at, thing.from);
            thing.began = 1.0 - thing.way;
            thing.thrown = -thing.speed;
        } else {
            double thrown = 0.0;
            if (thing.flying) {
                thrown = thrown_to(thing, goal);
                thing.from_air = true;
                thing.air = thing.box;
                /* With the picture of the end it is nearer, which may not be
                 * the one it goes to. */
                SoliumMorph *nearer = thing.way < 0.5 ? thing.from : thing.at;
                if (nearer == goal) {
                    nearer = nearer == thing.at ? thing.from : thing.at;
                }
                thing.at = nearer;
            } else {
                ++g_flying;
                thing.from_air = false;
            }
            thing.from = thing.at;
            thing.at = goal;
            thing.began = 0.0;
            thing.thrown = thrown;
        }
        thing.flying = true;
        thing.since = now;
        thing.way = thing.began;
        thing.speed = thing.thrown;
    }

    static void tell(SoliumMorph *end, double progress, bool flying)
    {
        const QPointer<SoliumMorph> still = end;
        if (end->m_flying != flying) {
            end->m_flying = flying;
            emit end->flyingChanged();
        }
        if (still != nullptr && end->m_progress != progress) {
            end->m_progress = progress;
            emit end->progressChanged();
        }
    }

    /* Leave the end's item out of its own place, or put it back. */
    static void hide(SoliumMorph *end, bool hidden, bool disabled)
    {
        QQuickItem *item = end->m_item;
        if (item == nullptr || end->m_hosting == nullptr || item->window() == nullptr) {
            return;
        }
        if (disabled != end->m_disabled) {
            end->m_disabled = disabled;
            if (disabled) {
                /* Its own, whatever its parents say. */
                const QQuickItem *parent = item->parentItem();
                end->m_was_enabled =
                    item->isEnabled() || (parent != nullptr && !parent->isEnabled());
                item->setEnabled(false);
            } else {
                item->setEnabled(end->m_was_enabled);
            }
        }
        if (hidden && end->m_shot == nullptr) {
            end->m_shot = shot_in(item);
        }
        if (hidden != end->m_hidden) {
            end->m_hidden = hidden;
            end->m_hosting->regions_dirty = true;
            if (end->m_shot != nullptr) {
                end->m_shot->setProperty("hides", hidden);
            }
        }
    }

    /* Draw the flight in one of its ends' scenes: that end's picture at
     * `share`, over as much of the box's own colour as is missing of it. */
    static void draw(SoliumMorph *end, const Box &box, double share, double card, bool above)
    {
        if (end->m_shot == nullptr) {
            end->m_shot = shot_in(end->m_item);
        }
        QQuickItem *shot = end->m_shot;
        if (shot == nullptr) {
            return;
        }
        const QQuickItem *item = end->m_item;
        shot->setSize(QSizeF(box.width, box.height));
        shot->setPosition(box.centre - end->m_hosting->origin
                          - QPointF(box.width, box.height) / 2.0);
        shot->setRotation(box.turn);
        shot->setZ(above ? 1e6 + 1.0 : 1e6);
        const QRectF lies = lies_in(box, item);
        shot->setProperty("lies", lies);
        shot->setProperty("share", share);
        if (auto *under = shot->findChild<QQuickItem *>(QStringLiteral("card"))) {
            const double alpha = box.fill[3];
            const auto straight = [&box, alpha](int part) {
                return float(alpha > 0.0 ? std::clamp(box.fill[part] / alpha, 0.0, 1.0) : 0.0);
            };
            under->setVisible(card > 0.0);
            under->setProperty("color", QColor::fromRgbF(straight(0), straight(1), straight(2),
                                                         float(std::clamp(card, 0.0, 1.0))));
            static constexpr const char *kEach[4] = {"topLeftRadius", "topRightRadius",
                                                     "bottomRightRadius", "bottomLeftRadius"};
            under->setProperty("radius", box.radii[0]);
            for (int corner = 0; corner < 4; ++corner) {
                under->setProperty(kEach[corner], box.radii[corner]);
            }
        }
        if (auto *picture = static_cast<PictureItem *>(
                shot->findChild<QQuickItem *>(QStringLiteral("byHand")))) {
            picture->setSize(shot->size());
            picture->rounded.size = shot->size();
            std::copy(box.radii, box.radii + 4, picture->rounded.radii);
            picture->rounded.smoothing = box.smoothing;
            picture->rounded.opacity = share;
            picture->rounded.lies = lies;
            picture->update();
        }
        shot->setVisible(true);
        end->m_hosting->regions_dirty = true;
    }

    /* Where the end's picture lies in the box: over all of it, its shape
     * kept, its middle in the middle. */
    static QRectF lies_in(const Box &box, const QQuickItem *item)
    {
        const double wide = std::max(item->width(), 1e-3), high = std::max(item->height(), 1e-3);
        const double zoom = std::max(box.width / wide, box.height / high);
        return QRectF((box.width - wide * zoom) / 2.0, (box.height - high * zoom) / 2.0,
                      wide * zoom, high * zoom);
    }

    /* Which of the flight's ends is drawn over the other. */
    bool above(const SoliumMorph *one, const SoliumMorph *other) const
    {
        if (one->m_hosting->height != other->m_hosting->height) {
            return one->m_hosting->height > other->m_hosting->height;
        }
        return ends.indexOf(one) > ends.indexOf(other);
    }

    void fly(Thing &thing)
    {
        SoliumMorph *at = thing.at, *from = thing.from;
        const Box to = box_of(at);
        const Box start = thing.from_air ? thing.air : box_of(from);
        thing.box = between(start, to, thing.way);
        const double way = std::clamp(thing.way, 0.0, 1.0);
        const double here = way * to.opacity;
        const double there = (1.0 - way) * box_of(from).opacity;
        /* What the two pictures leave of the box's colour: none at either
         * end, where one picture is all of it. */
        const double own_to = at->m_item->inherits("QQuickRectangle") ? to.fill[3] : 0.0;
        const double own_from = from->m_item->inherits("QQuickRectangle")
            ? from->m_item->property("color").value<QColor>().alphaF()
            : 0.0;
        const double covered = 1.0 - (1.0 - own_from * there) * (1.0 - own_to * here);
        const double whole = thing.box.fill[3] * thing.box.opacity;
        const double card = covered < 0.999 ? std::max(0.0, (whole - covered) / (1.0 - covered))
                                            : 0.0;
        const bool on_top = above(at, from);
        draw(from, thing.box, there, on_top ? card : 0.0, !on_top);
        draw(at, thing.box, here, on_top ? 0.0 : card, on_top);
    }

    void step(double now)
    {
        if (!changed && g_flying == 0) {
            return;
        }
        if (std::exchange(changed, false)) {
            QList<QString> names = things.keys();
            for (const SoliumMorph *end : std::as_const(ends)) {
                if (placed(end) && !names.contains(key(end))) {
                    names.append(key(end));
                }
            }
            for (const QString &name : std::as_const(names)) {
                SoliumMorph *goal = wanted(name);
                Thing &thing = things[name];
                if (thing.flying && thing.from == nullptr) {
                    land(thing);
                }
                if (goal != thing.at) {
                    send(thing, goal, now);
                }
                if (goal == nullptr && thing.at == nullptr) {
                    /* One that is nowhere, and may never be named again. */
                    things.remove(name);
                }
            }
        }
        for (auto each = things.begin(); each != things.end(); ++each) {
            Thing &thing = *each;
            if (!thing.flying) {
                continue;
            }
            /* One flight at a time: the window's. */
            if (windows.contains(each.key())) {
                land(thing);
                continue;
            }
            if (!placed(thing.at) || !placed(thing.from)) {
                land(thing);
                continue;
            }
            solium_hosting_polish(thing.at->m_hosting);
            if (thing.from->m_hosting != thing.at->m_hosting) {
                solium_hosting_polish(thing.from->m_hosting);
            }
            thing.way = g_spring(thing.at->m_stiffness, thing.at->m_damping, thing.at->m_mass,
                                 thing.began, thing.thrown, std::max(0.0, now - thing.since),
                                 &thing.speed);
            const double span = std::max(
                100.0, span_of(thing.from_air ? thing.air : box_of(thing.from),
                               box_of(thing.at)));
            if ((std::abs(1.0 - thing.way) * span < kNear
                 && std::abs(thing.speed) * span < kSlow)
                || now - thing.since > kLongest) {
                land(thing);
            }
        }
        /* Told first, since what a scene binds to it may move the ends. */
        const QList<SoliumMorph *> told = ends;
        for (SoliumMorph *end : told) {
            if (!ends.contains(end) || !placed(end)) {
                continue;
            }
            const auto window = windows.constFind(key(end));
            if (window != windows.constEnd()) {
                tell(end, 1.0 - window->way, window->flying);
                continue;
            }
            const Thing thing = things.value(key(end));
            const bool flies = thing.flying && (end == thing.at || end == thing.from);
            const double here = end == thing.at ? (flies ? thing.way : 1.0)
                : flies                         ? 1.0 - thing.way
                                                : 0.0;
            tell(end, std::clamp(here, 0.0, 1.0), flies);
        }
        for (SoliumMorph *end : std::as_const(ends)) {
            if (!placed(end)) {
                hide(end, false, false);
                continue;
            }
            const Thing &thing = things[key(end)];
            const bool out = windows.contains(key(end));
            const bool flies = !out && thing.flying && (end == thing.at || end == thing.from);
            const bool away = out || end != thing.at;
            /* A window nearer its item than its own place is still pressed as
             * the item.
             * `state::tests::real_client::reflow_on_close::flights::a_press_in_flight_lands_on_the_nearer_end`. */
            const bool deaf = out ? windows.value(key(end)).way >= 0.5 : away;
            hide(end, (flies || away) && !end->m_keep, deaf && !end->m_keep);
            if (!flies && end->m_shot != nullptr && end->m_shot->isVisible()) {
                end->m_shot->setVisible(false);
                end->m_hosting->regions_dirty = true;
            }
        }
        for (Thing &thing : things) {
            if (thing.flying && placed(thing.at) && placed(thing.from)) {
                fly(thing);
            }
        }
    }

    const Thing *flight_of(const SoliumMorph *end) const
    {
        const auto found = things.constFind(key(end));
        return found != things.constEnd() && found->flying
                && (found->at == end || found->from == end)
            ? &*found
            : nullptr;
    }

    SoliumMorph *end_of(const QQuickItem *item) const
    {
        for (const QQuickItem *each = item; each != nullptr; each = each->parentItem()) {
            for (SoliumMorph *end : ends) {
                if (end->m_item == each && placed(end)) {
                    return end;
                }
            }
        }
        return nullptr;
    }

    void region(QQuickItem *item, SoliumQmlRegion *region, double radii[4]) const
    {
        const SoliumMorph *end = ends.isEmpty() ? nullptr : end_of(item);
        if (end == nullptr || end->m_keep) {
            return;
        }
        const Thing *flight = flight_of(end);
        if (flight == nullptr) {
            if (end->m_hidden) {
                region->opacity = 0.0;
            }
            return;
        }
        const QQuickItem *shot = end->m_shot;
        if (shot == nullptr) {
            return;
        }
        const Box &box = flight->box;
        const double way = std::clamp(flight->way, 0.0, 1.0);
        double share = end == flight->at ? way : 1.0 - way;
        /* The card is in the picture the box shows a share of. */
        region->picture_card = 0.0;
        /* In its scene's own opacity, its item's `visible` left out: the
         * flight is drawn whatever that says. */
        double opacity = box_of(end).opacity;
        const QRectF whole(0.0, 0.0, box.width, box.height);
        const bool own = item == end->m_item;
        if (own) {
            const SoliumMorph *other = end == flight->at ? flight->from : flight->at;
            /* The lower of two stays whole under the other, so what is seen
             * through them does not thin out half way. */
            if (above(other, end) && has_material(other)) {
                share = share > 0.0 ? 1.0 : 0.0;
            }
            region->width = box.width;
            region->height = box.height;
            std::copy(box.radii, box.radii + 4, radii);
            region->smoothing = box.smoothing;
            const QPointF corners[4] = {whole.topLeft(), whole.topRight(), whole.bottomRight(),
                                        whole.bottomLeft()};
            put(shot, corners, region);
            region->clipped = 0;
        } else {
            const QRectF lies = lies_in(box, end->m_item);
            const double zoom = lies.width() / std::max(end->m_item->width(), 1e-3);
            QPointF corners[4];
            for (int corner = 0; corner < 4; ++corner) {
                const QPointF at = end->m_item->mapFromScene(
                    QPointF(region->corners[2 * corner], region->corners[2 * corner + 1]));
                corners[corner] = lies.topLeft() + at * zoom;
            }
            put(shot, corners, region);
            for (const QQuickItem *each = item; each != end->m_item; each = each->parentItem()) {
                opacity *= each->opacity();
            }
            if (end->m_item->isVisible() && !item->isVisible()) {
                opacity = 0.0;
            }
            const QRectF inside = shot->mapRectToScene(whole);
            region->clipped = 1;
            region->clip[0] = inside.x();
            region->clip[1] = inside.y();
            region->clip[2] = inside.width();
            region->clip[3] = inside.height();
        }
        region->opacity = opacity * share;
    }

    static void put(const QQuickItem *shot, const QPointF corners[4], SoliumQmlRegion *region)
    {
        for (int corner = 0; corner < 4; ++corner) {
            const QPointF at = shot->mapToScene(corners[corner]);
            region->corners[2 * corner] = at.x();
            region->corners[2 * corner + 1] = at.y();
        }
    }

    static bool has_material(const SoliumMorph *end)
    {
        const auto *own = qobject_cast<SoliumAttached *>(
            qmlAttachedPropertiesObject<SoliumAttachedType>(end->m_item, false));
        return own != nullptr && !own->materialJson().isEmpty();
    }

    void forget(SoliumHosting *hosting)
    {
        for (SoliumMorph *each : std::as_const(every)) {
            if (each->m_hosting == hosting && !ends.contains(each)) {
                each->m_hosting = nullptr;
            }
        }
        for (SoliumMorph *end : std::as_const(ends)) {
            if (end->m_hosting == hosting) {
                end->m_hosting = nullptr;
                changed = true;
            }
        }
        ends.removeIf([](const SoliumMorph *end) { return end->m_hosting == nullptr; });
        for (Thing &thing : things) {
            if (thing.flying
                && (thing.at == nullptr || thing.at->m_hosting == nullptr || thing.from == nullptr
                    || thing.from->m_hosting == nullptr)) {
                land(thing);
            }
            if (thing.at != nullptr && thing.at->m_hosting == nullptr) {
                thing.at = nullptr;
            }
        }
    }
};

SoliumMorph::SoliumMorph(QQuickItem *item, SoliumHosting *hosting)
    : QObject(item), m_item(item), m_hosting(hosting)
{
    SoliumMorphs::all().every.append(this);
    if (hosting != nullptr && hosting->windowed) {
        m_progress = std::clamp(hosting->way, 0.0, 1.0);
        m_flying = hosting->on_its_way;
    }
}

SoliumMorph::~SoliumMorph()
{
    SoliumMorphs::all().every.removeAll(this);
    SoliumMorphs::all().leave(this);
    if (m_shot != nullptr) {
        m_shot->setVisible(false);
        m_shot->deleteLater();
    }
}

void SoliumMorph::setName(const QString &name)
{
    if (name == m_name) {
        return;
    }
    m_name = name;
    if (m_hosting != nullptr && m_item != nullptr) {
        SoliumMorphs::all().join(this);
    }
    emit nameChanged();
}

void SoliumMorph::setPart(const QString &part)
{
    if (part != m_part) {
        m_part = part;
        emit partChanged();
    }
}

void SoliumMorph::setActive(bool active)
{
    if (active) {
        /* One that says so is before one that only is by default. */
        m_activated = active != m_active || m_activated == 0 ? ++g_activations : m_activated;
    }
    if (active != m_active) {
        m_active = active;
        emit activeChanged();
    }
    SoliumMorphs::all().ask(this);
}

void SoliumMorph::setKeep(bool keep)
{
    if (keep != m_keep) {
        m_keep = keep;
        SoliumMorphs::all().ask(this);
        emit keepChanged();
    }
}

extern "C" void solium_qml_set_spring(SoliumQmlSpring spring)
{
    g_spring = spring;
}

extern "C" void solium_qml_morphs_step(double seconds)
{
    SoliumMorphs::all().step(seconds);
}

bool solium_morphs_flying()
{
    return g_flying > 0;
}

bool solium_morphs_flying_in(const SoliumHosting *hosting)
{
    if (g_flying == 0 || hosting == nullptr) {
        return false;
    }
    for (const SoliumMorphs::Thing &thing : std::as_const(SoliumMorphs::all().things)) {
        const auto in = [hosting](const SoliumMorph *end) {
            return end != nullptr && end->flying() && solium_hosting_of(end->parent()) == hosting;
        };
        if (thing.flying && (in(thing.at) || in(thing.from))) {
            return true;
        }
    }
    return false;
}

bool solium_morph_away(const QQuickItem *item)
{
    const SoliumMorphs &all = SoliumMorphs::all();
    if (all.ends.isEmpty()) {
        return false;
    }
    for (const SoliumMorph *end : all.ends) {
        if (end->parent() == item) {
            return !end->name().isEmpty() && !end->keep()
                && (end->flying() || end->progress() <= 0.0);
        }
    }
    return false;
}

void solium_morph_region(QQuickItem *item, SoliumQmlRegion *region, double radii[4])
{
    SoliumMorphs::all().region(item, region, radii);
}

void solium_morph_forget(SoliumHosting *hosting)
{
    SoliumMorphs::all().forget(hosting);
}

SoliumMorph *solium_morph_holder(const SoliumHosting *hosting, const QString &name)
{
    const SoliumMorphs &all = SoliumMorphs::all();
    for (SoliumMorph *end : all.ends) {
        if (end->hosting() != hosting || end->name() != name || !SoliumMorphs::placed(end)) {
            continue;
        }
        const auto thing = all.things.constFind(SoliumMorphs::key(end));
        if (thing != all.things.constEnd() && thing->at == end) {
            return end;
        }
    }
    return nullptr;
}

QList<SoliumMorph *> solium_morphs_of(const SoliumHosting *hosting)
{
    QList<SoliumMorph *> found;
    for (SoliumMorph *each : std::as_const(SoliumMorphs::all().every)) {
        if (each->hosting() == hosting && each->item() != nullptr) {
            found.append(each);
        }
    }
    return found;
}

extern "C" void solium_qml_window_end(const char *monitor, const char *name, double way, int flying)
{
    SoliumMorphs &all = SoliumMorphs::all();
    const QString key = QLatin1Char('S') + QString::fromUtf8(monitor) + QLatin1Char('\n')
        + QString::fromUtf8(name);
    if (way < 0.0) {
        all.changed |= all.windows.remove(key) > 0;
        return;
    }
    SoliumMorphs::Window &window = all.windows[key];
    const double share = std::clamp(way, 0.0, 1.0);
    if (!all.changed && window.way == share && window.flying == (flying != 0)) {
        return;
    }
    window.way = share;
    window.flying = flying != 0;
    all.changed = true;
}

extern "C" void solium_qml_hosting_way(SoliumHosting *hosting, double way, int flying)
{
    if (hosting == nullptr) {
        return;
    }
    hosting->way = std::clamp(way, 0.0, 1.0);
    hosting->on_its_way = flying != 0;
    if (!std::exchange(hosting->windowed, true)) {
        SoliumMorphs::all().changed = true;
    }
    for (SoliumMorph *each : solium_morphs_of(hosting)) {
        /* One may take another with it. */
        if (SoliumMorphs::all().every.contains(each)) {
            SoliumMorphs::tell(each, hosting->way, hosting->on_its_way);
        }
    }
}
