#include <QtCore/QString>

#include "flight.h"

#include "attached.h"
#include "host.h"
#include "morph.h"
#include "region.h"

#include <QtCore/QHash>
#include <QtGui/QColor>
#include <QtQml/QQmlComponent>
#include <QtQml/QQmlEngine>
#include <QtQuick/QQuickItem>
#include <QtQuick/QQuickWindow>

#include <algorithm>
#include <cmath>
#include <cstring>

namespace {

/* An item's live picture, and what leaves it out of its own place. */
const char *const kPicture = R"(
import QtQuick
ShaderEffectSource { live: true; hideSource: true; smooth: false }
)";

/* The room round an item's picture for what a text draws past its own box,
 * in logical pixels, and between two pictures, in the picture's own. */
constexpr double kRoom = 2.0;
constexpr int kGap = 2;

QQuickItem *picture_in(QQuickItem *item)
{
    QQmlEngine *engine = qmlEngine(item);
    if (engine == nullptr || item->window() == nullptr) {
        return nullptr;
    }
    static QHash<QQmlEngine *, QQmlComponent *> made;
    QQmlComponent *component = made.value(engine);
    if (component == nullptr) {
        component = new QQmlComponent(engine, engine);
        component->setData(kPicture, QUrl(QStringLiteral("file:///solium/Lifted.qml")));
        made.insert(engine, component);
        QObject::connect(engine, &QObject::destroyed, [engine] { made.remove(engine); });
    }
    auto *picture = qobject_cast<QQuickItem *>(component->create());
    if (picture == nullptr) {
        static bool warned = false;
        if (!warned) {
            warned = true;
            qWarning("an item cannot be lifted out of its scene: %s",
                     qPrintable(component->errorString()));
        }
        return nullptr;
    }
    QQmlEngine::setObjectOwnership(picture, QQmlEngine::CppOwnership);
    picture->setParent(item->window()->contentItem());
    picture->setParentItem(item->window()->contentItem());
    picture->setZ(2e6);
    picture->setProperty("sourceItem", QVariant::fromValue(item));
    return picture;
}

/* What of the item is drawn: a text's own letters, which the box it is laid
 * out in may be far larger than, or all of it. In the item's own pixels. */
QRectF drawn_of(const QQuickItem *item)
{
    const QRectF whole(0.0, 0.0, item->width(), item->height());
    if (!item->inherits("QQuickText")) {
        return whole;
    }
    const double wide = std::min(item->property("contentWidth").toDouble(),
                                 std::max(whole.width(), 1.0));
    const double high = item->property("contentHeight").toDouble();
    if (wide <= 0.0 || high <= 0.0) {
        return whole;
    }
    const auto part = [](int alignment, int end, int centre, double room) {
        if ((alignment & end) != 0) {
            return room;
        }
        return (alignment & centre) != 0 ? room / 2.0 : 0.0;
    };
    const double x = part(item->property("effectiveHorizontalAlignment").toInt(), Qt::AlignRight,
                          Qt::AlignHCenter, whole.width() - wide);
    const double y = part(item->property("verticalAlignment").toInt(), Qt::AlignBottom,
                          Qt::AlignVCenter, whole.height() - high);
    return QRectF(x, y, wide, high);
}

int fit_of(const SoliumMorph *morph)
{
    const QString fit = morph->fit();
    if (fit == QLatin1String("cover")) {
        return 0;
    }
    if (fit == QLatin1String("start")) {
        return 1;
    }
    if (fit == QLatin1String("stretch")) {
        return 2;
    }
    const QQuickItem *item = morph->item();
    return item->inherits("QQuickText") ? 1 : item->inherits("QQuickImageBase") ? 0 : 2;
}

/* The end's item: the window's whole scene when it has no name. */
bool inside(const QQuickItem *item, const QQuickItem *end)
{
    return end == nullptr || end->isAncestorOf(item);
}

struct Shelf
{
    int x = 0, y = 0, high = 0, wide = 0;
    QPoint put(QSize size)
    {
        if (x > 0 && x + size.width() > wide) {
            y += high + kGap;
            x = 0;
            high = 0;
        }
        const QPoint at(x, y);
        x += size.width() + kGap;
        high = std::max(high, size.height());
        return at;
    }
    int bottom() const { return y + high; }
};

} // namespace

int solium_flight_parts(SoliumHosting *hosting, const QString &name, QByteArray &names)
{
    names.clear();
    const SoliumMorph *end = nullptr;
    if (!name.isEmpty()) {
        end = solium_morph_holder(hosting, name);
        if (end == nullptr || !end->item()->isVisible() || end->item()->width() <= 0.0
            || end->item()->height() <= 0.0) {
            return 0;
        }
    }
    for (const SoliumMorph *each : solium_morphs_of(hosting)) {
        if (!each->part().isEmpty() && each->item()->isVisible()
            && inside(each->item(), end != nullptr ? end->item() : nullptr)) {
            names += each->part().toUtf8() + '\n';
        }
    }
    return 1;
}

int solium_flight_lift(SoliumHosting *hosting, const QString &name, const QStringList &parts,
                       QSize scene, double scale, SoliumQmlLifted *out, int most, int *strip)
{
    *strip = 0;
    QList<QPair<QString, const SoliumMorph *>> wanted;
    const SoliumMorph *end = nullptr;
    if (!name.isEmpty()) {
        end = solium_morph_holder(hosting, name);
        if (end == nullptr) {
            return 0;
        }
        wanted.append({QString(), end});
    }
    const QList<SoliumMorph *> here = solium_morphs_of(hosting);
    for (const QString &part : parts) {
        for (const SoliumMorph *each : here) {
            if (each->part() == part && each->item()->isVisible()
                && inside(each->item(), end != nullptr ? end->item() : nullptr)) {
                wanted.append({part, each});
                break;
            }
        }
    }
    Shelf shelf;
    shelf.wide = scene.width();
    QHash<QString, QPointer<QQuickItem>> kept;
    int count = 0;
    for (const auto &[part, morph] : std::as_const(wanted)) {
        QQuickItem *item = morph->item();
        if (count >= most || item->window() == nullptr) {
            break;
        }
        const QString key = QLatin1Char('/') + part;
        QPointer<QQuickItem> picture = hosting->lifted.take(key);
        if (picture == nullptr
            || picture->property("sourceItem").value<QQuickItem *>() != item) {
            if (picture != nullptr) {
                picture->setVisible(false);
                picture->setProperty("hideSource", false);
                picture->deleteLater();
            }
            picture = picture_in(item);
        }
        if (picture == nullptr) {
            continue;
        }
        kept.insert(key, picture);
        const QRectF drawn = drawn_of(item);
        const QPointF corner = item->mapToScene(drawn.topLeft());
        const QPointF far = item->mapToScene(drawn.bottomRight());
        const double zoom = drawn.width() > 0.0 ? std::abs(far.x() - corner.x()) / drawn.width()
                                                : 1.0;
        const double pixels = std::max(zoom, 1e-3) * scale;
        /* On the pixels the item itself is drawn on, so its picture is what
         * was there, to the pixel. */
        const double room = end == morph ? 0.0 : kRoom * scale;
        const double left = std::floor(corner.x() * scale - room);
        const double top = std::floor(corner.y() * scale - room);
        const double right = std::ceil(far.x() * scale + room);
        const double bottom = std::ceil(far.y() * scale + room);
        const QSize size(std::clamp(int(right - left), 1, 8192),
                         std::clamp(int(bottom - top), 1, 8192));
        const QPoint at = shelf.put(size);
        const QPointF inner(corner.x() * scale - left, corner.y() * scale - top);
        /* One that stays drawn while the thing is elsewhere stays here too. */
        picture->setProperty("hideSource", !(end == morph && morph->keep()));
        picture->setProperty("sourceRect",
                             QRectF(drawn.topLeft() - inner / pixels,
                                    QSizeF(size.width() / pixels, size.height() / pixels)));
        picture->setProperty("textureSize", size);
        picture->setPosition(QPointF(at.x() / scale, (scene.height() + kGap + at.y()) / scale));
        picture->setSize(QSizeF(size.width() / scale, size.height() / scale));

        SoliumQmlLifted &told = out[count++];
        told = SoliumQmlLifted{};
        const QByteArray text = part.toUtf8();
        std::strncpy(told.part, text.constData(), sizeof(told.part) - 1);
        told.rect[0] = corner.x();
        told.rect[1] = corner.y();
        told.rect[2] = drawn.width() * zoom;
        told.rect[3] = drawn.height() * zoom;
        told.tile[0] = at.x();
        told.tile[1] = scene.height() + kGap + at.y();
        told.tile[2] = size.width();
        told.tile[3] = size.height();
        told.inner[0] = inner.x();
        told.inner[1] = inner.y();
        told.fit = fit_of(morph);
        double radii[4];
        solium_region_radii(item, radii);
        const double least = std::min(told.rect[2], told.rect[3]) / 2.0;
        for (int each = 0; each < 4; ++each) {
            told.radii[each] = std::min(radii[each] * zoom, least);
        }
        told.smoothing = solium_region_smoothing(item);
        if (item->inherits("QQuickRectangle")) {
            const QColor fill = item->property("color").value<QColor>();
            told.fill[0] = fill.redF() * fill.alphaF();
            told.fill[1] = fill.greenF() * fill.alphaF();
            told.fill[2] = fill.blueF() * fill.alphaF();
            told.fill[3] = fill.alphaF();
        }
        told.opacity = 1.0;
        /* A part's own up to the end it is in, whose own is the flight's. */
        for (const QQuickItem *each = item; each != nullptr; each = each->parentItem()) {
            told.opacity *= each->opacity();
        }
    }
    for (const QPointer<QQuickItem> &left : std::as_const(hosting->lifted)) {
        if (left != nullptr) {
            left->setProperty("hideSource", false);
            left->setVisible(false);
            left->deleteLater();
        }
    }
    hosting->lifted = kept;
    /* In steps, so that a text a pixel higher asks for no new buffer. */
    constexpr int step = 64;
    *strip = count > 0 ? (shelf.bottom() + 2 * kGap + step - 1) / step * step : 0;
    return count;
}

void solium_flight_put_back(SoliumHosting *hosting)
{
    for (const QPointer<QQuickItem> &each : std::as_const(hosting->lifted)) {
        if (each != nullptr) {
            /* At once, and not when it goes: the item is drawn in its own
             * place in the very next frame. */
            each->setProperty("hideSource", false);
            each->setVisible(false);
            each->deleteLater();
        }
    }
    hosting->lifted.clear();
}
