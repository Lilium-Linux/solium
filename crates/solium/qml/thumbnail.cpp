#include "thumbnail.h"

#include "attached.h"
#include "host.h"
#include "region.h"
#include "rounded.h"

#include <QtGui/QOpenGLContext>
#include <QtGui/QPainter>
#include <QtGui/QPainterPath>
#include <QtGui/QImage>
#include <QtQml/QQmlContext>
#include <QtQml/QQmlEngine>
#include <QtQml/qqml.h>
#include <QtQuick/QQuickWindow>
#include <QtQuick/QSGRenderNode>
#include <QtQuick/QSGRendererInterface>
#include <QtQuick/private/qquickpixmap_p.h>

#include <algorithm>
#include <cmath>

namespace {

/* Takes what the scene has drawn under the item out of it. */
class HoleNode : public QSGRenderNode
{
public:
    explicit HoleNode(QQuickWindow *window) : m_window(window) {}

    /* Whether anything changed. */
    bool set(const QSizeF &size, const double radii[4])
    {
        if (size == m_size && std::equal(radii, radii + 4, m_radii)) {
            return false;
        }
        m_size = size;
        std::copy(radii, radii + 4, m_radii);
        return true;
    }

    StateFlags changedStates() const override
    {
        return BlendState | DepthState | StencilState | ScissorState | CullState | ColorState;
    }
    RenderingFlags flags() const override { return BoundedRectRendering; }
    QRectF rect() const override { return QRectF(QPointF(0.0, 0.0), m_size); }

    void render(const RenderState *state) override
    {
        QSGRendererInterface *renderer = m_window->rendererInterface();
        if (renderer->graphicsApi() == QSGRendererInterface::Software) {
            paint(state, static_cast<QPainter *>(renderer->getResource(
                             m_window, QSGRendererInterface::PainterResource)));
        } else if (QOpenGLContext *context = QOpenGLContext::currentContext()) {
            draw(state, context);
        }
    }

private:
    void paint(const RenderState *state, QPainter *painter)
    {
        if (painter == nullptr) {
            return;
        }
        painter->save();
        const QRegion *clip = state->clipRegion();
        if (clip != nullptr && !clip->isEmpty()) {
            painter->setClipRegion(*clip, Qt::ReplaceClip);
        }
        painter->setTransform(matrix()->toTransform());
        painter->setOpacity(inheritedOpacity());
        painter->setRenderHint(QPainter::Antialiasing);
        painter->setCompositionMode(QPainter::CompositionMode_DestinationOut);
        painter->fillPath(outline(), Qt::black);
        painter->restore();
    }

    QPainterPath outline() const
    {
        const qreal most = std::min(m_size.width(), m_size.height()) / 2.0;
        const auto radius = [&](int corner) { return std::min(qreal(m_radii[corner]), most); };
        const qreal w = m_size.width(), h = m_size.height();
        const qreal a = radius(0), b = radius(1), c = radius(2), d = radius(3);
        QPainterPath path(QPointF(a, 0.0));
        path.lineTo(w - b, 0.0);
        path.arcTo(QRectF(w - 2 * b, 0.0, 2 * b, 2 * b), 90.0, -90.0);
        path.lineTo(w, h - c);
        path.arcTo(QRectF(w - 2 * c, h - 2 * c, 2 * c, 2 * c), 0.0, -90.0);
        path.lineTo(d, h);
        path.arcTo(QRectF(0.0, h - 2 * d, 2 * d, 2 * d), 270.0, -90.0);
        path.lineTo(0.0, a);
        path.arcTo(QRectF(0.0, 0.0, 2 * a, 2 * a), 180.0, -90.0);
        path.closeSubpath();
        return path;
    }

    void draw(const RenderState *state, QOpenGLContext *context)
    {
        SoliumRounded hole;
        hole.size = m_size;
        std::copy(m_radii, m_radii + 4, hole.radii);
        hole.opacity = inheritedOpacity();
        const QRect inside = state->scissorRect();
        const int stencil = state->stencilValue();
        solium_rounded_draw(hole, *state->projectionMatrix(), *matrix(),
                            state->scissorEnabled() ? &inside : nullptr,
                            state->stencilEnabled() ? &stencil : nullptr,
                            m_window->effectiveDevicePixelRatio(), context);
    }

    QQuickWindow *m_window;
    QSizeF m_size;
    double m_radii[4] = {0.0, 0.0, 0.0, 0.0};
};

/* The item's own `Solium`, made when it is first asked for. */
SoliumAttached *attached(QObject *item)
{
    return qobject_cast<SoliumAttached *>(
        qmlAttachedPropertiesObject<SoliumAttachedType>(item, true));
}

} // namespace

SoliumThumbnail::SoliumThumbnail(QQuickItem *parent) : QQuickItem(parent)
{
    setFlag(ItemHasContents);
}

SoliumThumbnail::~SoliumThumbnail() = default;

/* Nothing of the scene is drawn again for what the compositor draws by, so its
 * regions are asked to be read. */
void SoliumThumbnail::again()
{
    if (SoliumAttached *own = attached(this)) {
        own->readAgain();
    }
}

void SoliumThumbnail::setSource(const QRectF &source)
{
    if (source != m_source) {
        m_source = source;
        again();
        emit partChanged();
    }
}

void SoliumThumbnail::setFind(const QUrl &find)
{
    if (find != m_find) {
        m_find = find;
        load();
        emit findChanged();
    }
}

void SoliumThumbnail::setFindEvery(int every)
{
    if (every != m_find_every) {
        m_find_every = every;
        again();
        emit findChanged();
    }
}

void SoliumThumbnail::setFound(const QVariantList &found)
{
    if (found != m_found) {
        m_found = found;
        emit foundChanged();
    }
}

/* Loaded as an `Image` loads it, whatever it is: a file, a picture of a
 * provider's, one over the network. */
void SoliumThumbnail::load()
{
    if (!isComponentComplete()) {
        return;
    }
    m_picture.reset();
    if (m_find.isEmpty()) {
        seek(QByteArray());
        return;
    }
    QQmlEngine *engine = qmlEngine(this);
    if (engine == nullptr) {
        return;
    }
    m_picture = std::make_unique<QQuickPixmap>();
    m_picture->load(engine, qmlContext(this)->resolvedUrl(m_find),
                    QQuickPixmap::Asynchronous | QQuickPixmap::Cache);
    if (m_picture->isLoading()) {
        m_picture->connectFinished(this, SLOT(loaded()));
    } else {
        loaded();
    }
}

/* The middle square of it, which is what is left of one that is shown in a
 * square, made small: it is looked for by its colours and not by its detail. */
void SoliumThumbnail::loaded()
{
    QByteArray sought;
    const QImage image = m_picture && m_picture->isReady() ? m_picture->image() : QImage();
    m_picture.reset();
    if (!image.isNull()) {
        constexpr int side = 32;
        const int least = std::min(image.width(), image.height());
        const QImage small =
            image.copy((image.width() - least) / 2, (image.height() - least) / 2, least, least)
                .scaled(side, side, Qt::IgnoreAspectRatio, Qt::SmoothTransformation)
                .convertToFormat(QImage::Format_RGB888);
        sought.reserve(side * side * 3);
        for (int y = 0; y < side; ++y) {
            sought.append(reinterpret_cast<const char *>(small.constScanLine(y)), side * 3);
        }
    }
    seek(sought);
}

void SoliumThumbnail::seek(const QByteArray &sought)
{
    if (sought == m_sought) {
        return;
    }
    m_sought = sought;
    ++m_sought_revision;
    if (sought.isEmpty()) {
        setFound(QVariantList());
    }
    again();
}

/* Tell the scene's regions what this one is a picture of (`region.h`). */
void SoliumThumbnail::say()
{
    if (!isComponentComplete()) {
        return;
    }
    QByteArray picture;
    if (m_window > 0) {
        picture = "window:" + QByteArray::number(m_window);
    } else if (!m_monitor.isEmpty()) {
        picture = "monitor:" + m_monitor.toUtf8();
    } else if (!m_workspace.isEmpty()) {
        picture = "workspace:" + m_workspace.toUtf8();
    }
    if (SoliumAttached *own = attached(this)) {
        own->setPicture(picture);
    }
}

void SoliumThumbnail::setWindowId(int window)
{
    if (window != m_window) {
        m_window = window;
        say();
        emit subjectChanged();
    }
}

void SoliumThumbnail::setMonitor(const QString &monitor)
{
    if (monitor != m_monitor) {
        m_monitor = monitor;
        say();
        emit subjectChanged();
    }
}

void SoliumThumbnail::setWorkspace(const QString &workspace)
{
    if (workspace != m_workspace) {
        m_workspace = workspace;
        say();
        emit subjectChanged();
    }
}

void SoliumThumbnail::setRadius(qreal radius)
{
    if (radius != m_radius) {
        m_radius = radius;
        update();
        emit radiusChanged();
    }
}

void SoliumThumbnail::setColor(const QColor &color)
{
    if (color != m_color) {
        m_color = color;
        /* Nothing of the scene is drawn again for it, so its regions are
         * asked to be read. */
        if (SoliumAttached *own = attached(this)) {
            own->readAgain();
        }
        emit colorChanged();
    }
}

void SoliumThumbnail::setFit(const QString &fit)
{
    const bool covers = fit == QLatin1String("cover");
    if (covers != m_covers) {
        m_covers = covers;
        if (SoliumAttached *own = attached(this)) {
            own->readAgain();
        }
        emit fitChanged();
    }
}

void SoliumThumbnail::setInstead(bool instead)
{
    if (instead != m_instead) {
        m_instead = instead;
        if (SoliumAttached *own = attached(this)) {
            own->readAgain();
        }
        emit insteadChanged();
    }
}

void SoliumThumbnail::setShown(bool shown, const QRectF &place)
{
    if (place != m_place) {
        m_place = place;
        setImplicitSize(place.width(), place.height());
        emit sourceChanged();
    }
    if (shown != m_shown) {
        m_shown = shown;
        update();
        emit shownChanged();
    }
}

void SoliumThumbnail::componentComplete()
{
    QQuickItem::componentComplete();
    /* A radius of four is the attached object's, whose change is no change of
     * this item's own. */
    if (SoliumAttached *own = attached(this)) {
        connect(own, &SoliumAttached::radiusChanged, this, &QQuickItem::update);
    }
    say();
    load();
}

void SoliumThumbnail::itemChange(ItemChange change, const ItemChangeData &data)
{
    QQuickItem::itemChange(change, data);
    /* How large it is drawn decides how its edge is smoothed. */
    if (change == ItemSceneChange || change == ItemDevicePixelRatioHasChanged) {
        update();
    }
}

void SoliumThumbnail::geometryChange(const QRectF &now, const QRectF &before)
{
    QQuickItem::geometryChange(now, before);
    if (now.size() != before.size()) {
        update();
    }
}

QSGNode *SoliumThumbnail::updatePaintNode(QSGNode *node, UpdatePaintNodeData *)
{
    auto *hole = static_cast<HoleNode *>(node);
    if (!m_shown || width() <= 0.0 || height() <= 0.0) {
        delete hole;
        return nullptr;
    }
    if (hole == nullptr) {
        hole = new HoleNode(QQuickItem::window());
    }
    double radii[4];
    solium_region_radii(this, radii);
    if (hole->set(QSizeF(width(), height()), radii)) {
        hole->markDirty(QSGNode::DirtyMaterial);
    }
    return hole;
}
