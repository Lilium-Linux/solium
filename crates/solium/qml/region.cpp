#include "region.h"

#include "morph.h"

#include "attached.h"
#include "host.h"
#include "thumbnail.h"

#include <QtCore/QJsonArray>
#include <QtCore/QJsonDocument>
#include <QtCore/QJsonObject>
#include <QtCore/QJsonValue>
#include <QtCore/QVarLengthArray>
#include <QtGui/QColor>
#include <QtQml/QJSValue>
#include <QtQml/qqml.h>
#include <QtQuick/QQuickItem>

#include <unistd.h>

#include <algorithm>
#include <cmath>

namespace {

/* A value of a material as JSON: as `properties` of a surface read, but for a
 * colour, which an effect's param takes as its four numbers, red, green, blue
 * and alpha, each from 0 to 1, and so may be bound to one and animated.
 * `qml::region::tests::a_materials_colour_is_four_numbers`. */
QJsonValue json_of(const QVariant &value)
{
    if (value.userType() == qMetaTypeId<QJSValue>()) {
        return json_of(value.value<QJSValue>().toVariant(QJSValue::ConvertJSObjects));
    }
    switch (value.typeId()) {
    case QMetaType::QColor: {
        const QColor colour = value.value<QColor>();
        return QJsonArray{colour.redF(), colour.greenF(), colour.blueF(), colour.alphaF()};
    }
    case QMetaType::QVariantMap: {
        QJsonObject object;
        const QVariantMap map = value.toMap();
        for (auto each = map.cbegin(); each != map.cend(); ++each) {
            object.insert(each.key(), json_of(each.value()));
        }
        return object;
    }
    case QMetaType::QVariantList: {
        QJsonArray array;
        const QVariantList list = value.toList();
        for (const QVariant &each : list) {
            array.append(json_of(each));
        }
        return array;
    }
    default:
        return QJsonValue::fromVariant(value);
    }
}

/* A radius as four corners, top-left first and clockwise: one number for
 * all, or a list of four. Nothing for anything else.
 * `qml::region::tests::an_items_radius_is_its_regions`. */
bool corners_of(const QVariant &given, double out[4])
{
    QVariant value = given;
    if (value.userType() == qMetaTypeId<QJSValue>()) {
        value = value.value<QJSValue>().toVariant();
    }
    if (value.typeId() == QMetaType::QVariantList) {
        const QVariantList list = value.toList();
        if (list.size() != 4) {
            return false;
        }
        for (int corner = 0; corner < 4; ++corner) {
            out[corner] = std::max(0.0, list.at(corner).toDouble());
        }
        return true;
    }
    bool number = false;
    const double all = value.toDouble(&number);
    if (!number) {
        return false;
    }
    std::fill(out, out + 4, std::max(0.0, all));
    return true;
}

/* The corners an item itself draws: its `radius`, and each corner's own where
 * it has them (a `Rectangle`'s `topLeftRadius` and the rest). */
void own_corners(const QQuickItem *item, double out[4])
{
    std::fill(out, out + 4, 0.0);
    const QVariant all = item->property("radius");
    if (all.isValid()) {
        corners_of(all, out);
    }
    static constexpr const char *kEach[4] = {"topLeftRadius", "topRightRadius",
                                             "bottomRightRadius", "bottomLeftRadius"};
    for (int corner = 0; corner < 4; ++corner) {
        const QVariant own = item->property(kEach[corner]);
        if (own.isValid()) {
            out[corner] = std::max(0.0, own.toDouble());
        }
    }
}

/* Whether a `Rectangle` is filled with a gradient: its property is a script's
 * value, which a null one is inside. */
bool has_gradient(const QQuickItem *rectangle)
{
    const QVariant gradient = rectangle->property("gradient");
    if (gradient.userType() == qMetaTypeId<QJSValue>()) {
        const auto value = gradient.value<QJSValue>();
        return !value.isNull() && !value.isUndefined();
    }
    return !gradient.isNull();
}

/* How opaque the cards an item is on are where it is, each at the opacity its
 * ancestors leave it: every `Rectangle` of one colour the item is in whole.
 * What else the scene draws there is not known.
 * `qml::region::tests::a_thumbnail_knows_how_opaque_the_card_it_is_on_is`. */
double card_under(const QQuickItem *item)
{
    /* Less a hair: one laid out by division to lie on the whole of its card
     * comes out a rounding larger than it. */
    constexpr double hair = 0.01;
    const QRectF own = QRectF(0.0, 0.0, item->width(), item->height())
                           .adjusted(hair, hair, -hair, -hair);
    double through = 1.0;
    for (const QQuickItem *each = item->parentItem(); each != nullptr; each = each->parentItem()) {
        if (!each->inherits("QQuickRectangle")
            || has_gradient(each)
            || !QRectF(0.0, 0.0, each->width(), each->height())
                    .contains(item->mapRectToItem(each, own))) {
            continue;
        }
        double alpha = each->property("color").value<QColor>().alphaF();
        for (const QQuickItem *over = each; over != nullptr; over = over->parentItem()) {
            alpha *= over->opacity();
        }
        through *= 1.0 - alpha;
    }
    return 1.0 - through;
}

} // namespace

void solium_region_place(QQuickItem *item, SoliumQmlRegion *out)
{
    out->width = item->width();
    out->height = item->height();
    const QPointF corners[4] = {
        item->mapToScene(QPointF(0.0, 0.0)),
        item->mapToScene(QPointF(out->width, 0.0)),
        item->mapToScene(QPointF(out->width, out->height)),
        item->mapToScene(QPointF(0.0, out->height)),
    };
    for (int corner = 0; corner < 4; ++corner) {
        out->corners[2 * corner] = corners[corner].x();
        out->corners[2 * corner + 1] = corners[corner].y();
    }
    double opacity = item->isVisible() ? 1.0 : 0.0;
    bool clipped = false;
    QRectF clip;
    for (QQuickItem *each = item; each != nullptr; each = each->parentItem()) {
        opacity *= each->opacity();
        if (each != item && each->clip()) {
            const QRectF own = each->mapRectToScene(each->clipRect());
            clip = clipped ? clip.intersected(own) : own;
            clipped = true;
        }
    }
    out->opacity = opacity;
    out->own_opacity = item->opacity();
    out->clipped = clipped ? 1 : 0;
    out->clip[0] = clip.x();
    out->clip[1] = clip.y();
    out->clip[2] = clip.width();
    out->clip[3] = clip.height();
}

SoliumAttached::~SoliumAttached()
{
    if (m_hosting != nullptr) {
        m_hosting->regions.removeAll(this);
        m_hosting->regions_dirty = true;
    }
}

QQuickItem *SoliumAttached::regionItem() const
{
    return qobject_cast<QQuickItem *>(m_item);
}

/* Join the scene's regions, or leave them, as it has a name or a material or
 * has neither, and have them read again. An object that is no item has no
 * place to draw at, and the log says so, once. */
void SoliumAttached::registerRegion()
{
    const bool wanted =
        !m_region.isEmpty() || !m_material_json.isEmpty() || !m_picture.isEmpty();
    if (wanted && m_hosting == nullptr) {
        SoliumHosting *hosting = solium_hosting_of(m_item);
        if (hosting == nullptr) {
            return;
        }
        if (regionItem() == nullptr) {
            static bool warned = false;
            if (!warned) {
                warned = true;
                qWarning("Solium.region and Solium.material are an item's; this %s is none",
                         m_item != nullptr ? m_item->metaObject()->className() : "object");
            }
            return;
        }
        if (m_region_id == 0) {
            static unsigned int last = 0;
            m_region_id = ++last;
        }
        m_hosting = hosting;
        m_hosting->regions.append(this);
    }
    if (m_hosting == nullptr) {
        return;
    }
    m_hosting->regions_dirty = true;
    solium_qml_touched();
    if (!wanted) {
        m_hosting->regions.removeAll(this);
        m_hosting = nullptr;
        setDrawn(false);
    }
}

void SoliumAttached::setRegion(const QString &region)
{
    if (region != m_region) {
        m_region = region;
        registerRegion();
        emit regionChanged();
    }
}

void SoliumAttached::setMaterial(const QVariant &material)
{
    /* Told apart as JSON: a binding that gives an object makes a new one each
     * time it runs, which is no change when it says the same.
     * `qml::region::tests::a_material_that_says_the_same_is_no_change`. */
    const QJsonValue value = json_of(material);
    const bool none = value.isNull() || value.isUndefined() || value == QJsonValue(false)
        || (value.isString() && value.toString().isEmpty());
    const QByteArray json = none
        ? QByteArray()
        : QJsonDocument(QJsonObject{{QStringLiteral("material"), value}})
              .toJson(QJsonDocument::Compact);
    m_material = material;
    if (json == m_material_json) {
        return;
    }
    m_material_json = json;
    ++m_material_revision;
    registerRegion();
    emit materialChanged();
}

void SoliumAttached::setRadius(const QVariant &radius)
{
    if (radius == m_radius) {
        return;
    }
    m_radius = radius;
    double corners[4];
    if (radius.isValid() && !corners_of(radius, corners)) {
        qWarning("Solium.radius is a number, or four: top-left, top-right, bottom-right, "
                 "bottom-left");
    }
    registerRegion();
    emit radiusChanged();
}

void SoliumAttached::setSmoothing(qreal smoothing)
{
    /* Said once an item: a spring that drives it may pass an end every frame.
     * One that is not a number is none. */
    const qreal held = std::isnan(smoothing) ? 0.0 : std::clamp(smoothing, 0.0, 1.0);
    if (held != smoothing && !m_said_smoothing) {
        m_said_smoothing = true;
        qWarning("Solium.smoothing is a number from 0 to 1; %g is taken as %g", double(smoothing),
                 double(held));
    }
    if (held == m_smoothing) {
        return;
    }
    m_smoothing = held;
    registerRegion();
    emit smoothingChanged();
}

void SoliumAttached::setPicture(const QByteArray &picture)
{
    if (picture != m_picture) {
        m_picture = picture;
        registerRegion();
    }
}

void SoliumAttached::setDrawn(bool drawn)
{
    if (drawn != m_drawn) {
        m_drawn = drawn;
        emit materialStateChanged();
    }
}

namespace {

void radii_of(const SoliumAttached *attached, const QQuickItem *item, double out[4])
{
    if (attached == nullptr || !attached->radius().isValid()
        || !corners_of(attached->radius(), out)) {
        own_corners(item, out);
    }
}

} // namespace

double solium_region_smoothing(QQuickItem *item)
{
    const auto *attached = qobject_cast<const SoliumAttached *>(
        qmlAttachedPropertiesObject<SoliumAttachedType>(item, false));
    return attached == nullptr ? 0.0 : attached->smoothing();
}

void solium_region_radii(QQuickItem *item, double out[4])
{
    radii_of(qobject_cast<SoliumAttached *>(
                 qmlAttachedPropertiesObject<SoliumAttachedType>(item, false)),
             item, out);
}

namespace {

/* Where an item is in the order its scene paints: at each level down from the
 * root its `z`, and its place among its siblings. */
struct Painted
{
    const SoliumAttached *region;
    QVarLengthArray<std::pair<qreal, qsizetype>, 16> path;

    /* Siblings go by `z` and then as they were declared. What is in an item
     * goes over it, unless its `z` is under 0. */
    bool operator<(const Painted &other) const
    {
        const qsizetype shared = qMin(path.size(), other.path.size());
        for (qsizetype level = 0; level < shared; ++level) {
            if (path[level] != other.path[level]) {
                return path[level] < other.path[level];
            }
        }
        if (path.size() == other.path.size()) {
            return false;
        }
        return path.size() > shared ? path[shared].first < 0 : other.path[shared].first >= 0;
    }
};

/* The regions, put in the order their items are painted in. */
void in_paint_order(QList<SoliumAttached *> &regions)
{
    if (regions.size() < 2) {
        return;
    }
    QList<Painted> painted;
    painted.reserve(regions.size());
    for (SoliumAttached *each : std::as_const(regions)) {
        Painted &one = painted.emplace_back(Painted{each, {}});
        for (QQuickItem *item = each->regionItem(); item != nullptr; item = item->parentItem()) {
            const QQuickItem *parent = item->parentItem();
            one.path.append({item->z(), parent == nullptr ? 0 : parent->childItems().indexOf(item)});
        }
        std::reverse(one.path.begin(), one.path.end());
    }
    std::stable_sort(painted.begin(), painted.end());
    for (qsizetype at = 0; at < painted.size(); ++at) {
        regions[at] = const_cast<SoliumAttached *>(painted[at].region);
    }
}
} // namespace

int solium_regions_read(SoliumHosting *hosting, QList<QByteArray> &names, SoliumQmlRegion *out,
                        int cap)
{
    names.clear();
    hosting->regions_dirty = false;
    in_paint_order(hosting->regions);
    int count = 0;
    for (const SoliumAttached *each : std::as_const(hosting->regions)) {
        QQuickItem *item = each->regionItem();
        // One out of its scene is drawn nowhere, and a delegate a view let go
        // of is that for a moment before it is deleted.
        if (item == nullptr || item->window() == nullptr) {
            continue;
        }
        if (count < cap) {
            SoliumQmlRegion &region = out[count];
            region = SoliumQmlRegion{};
            region.id = each->regionId();
            names.append(each->region().toUtf8());
            region.name = names.last().constData();
            region.material = each->materialJson().constData();
            region.material_revision = each->materialRevision();
            solium_region_place(item, &region);
            region.picture = each->picture().constData();
            if (const auto *thumbnail = qobject_cast<const SoliumThumbnail *>(item)) {
                const QColor under = thumbnail->color();
                region.picture_color[0] = under.redF() * under.alphaF();
                region.picture_color[1] = under.greenF() * under.alphaF();
                region.picture_color[2] = under.blueF() * under.alphaF();
                region.picture_color[3] = under.alphaF();
                region.picture_card = card_under(item);
                region.picture_instead = thumbnail->isInstead() ? 1 : 0;
                region.picture_covers = thumbnail->covers() ? 1 : 0;
                region.picture_texture = !thumbnail->isLent() ? 0 : thumbnail->isReady() ? 2 : 1;
                thumbnail->source().getRect(&region.picture_part[0], &region.picture_part[1],
                                            &region.picture_part[2], &region.picture_part[3]);
            }
            radii_of(each, item, region.radii);
            region.smoothing = each->smoothing();
            solium_morph_region(item, &region, region.radii);
        }
        ++count;
    }
    return count;
}

void solium_regions_drawn(SoliumHosting *hosting, unsigned int id, bool drawn)
{
    for (SoliumAttached *each : std::as_const(hosting->regions)) {
        if (each->regionId() == id) {
            each->setDrawn(drawn);
            return;
        }
    }
}

void solium_regions_lent(SoliumHosting *hosting, unsigned int id, const SoliumLent &lent)
{
    for (SoliumAttached *each : std::as_const(hosting->regions)) {
        if (each->regionId() == id) {
            if (auto *thumbnail = qobject_cast<SoliumThumbnail *>(each->regionItem())) {
                thumbnail->lend(lent);
                return;
            }
        }
    }
    if (lent.fence >= 0) {
        ::close(lent.fence);
    }
}

void solium_regions_shown(SoliumHosting *hosting, unsigned int id, int shown, const QRectF &place)
{
    for (SoliumAttached *each : std::as_const(hosting->regions)) {
        if (each->regionId() == id) {
            if (auto *thumbnail = qobject_cast<SoliumThumbnail *>(each->regionItem())) {
                thumbnail->setShown(shown == 1, place, shown == 2);
            }
            return;
        }
    }
}
