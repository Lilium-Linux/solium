#include "thumbnail.h"

#include "attached.h"
#include "host.h"
#include "region.h"
#include "rounded.h"

#include <QtCore/QPointer>
#include <QtCore/QRunnable>
#include <QtGui/QOpenGLContext>
#include <QtGui/QOpenGLFunctions>
#include <QtGui/QPainter>
#include <QtGui/QPainterPath>
#include <QtQml/qqml.h>
#include <QtQuick/QQuickWindow>
#include <QtQuick/QSGImageNode>
#include <QtQuick/QSGRenderNode>
#include <QtQuick/QSGRendererInterface>
#include <QtQuick/QSGTexture>
#include <QtQuick/QSGTextureProvider>

#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <unistd.h>

#include <algorithm>
#include <cmath>
#include <utility>

/* `solium_effects::corner`'s `reach` and `power`, from the Rust side (qml.rs). */
extern "C" double solium_corner_reach(double r, double smoothing, double half);
extern "C" double solium_corner_power(double r, double a);

namespace {

/* Takes what the scene has drawn under the item out of it. */
class HoleNode : public QSGRenderNode
{
public:
    explicit HoleNode(QQuickWindow *window) : m_window(window) {}

    /* Whether anything changed. */
    bool set(const QSizeF &size, const double radii[4], double smoothing)
    {
        if (size == m_size && std::equal(radii, radii + 4, m_radii) && smoothing == m_smoothing) {
            return false;
        }
        m_size = size;
        std::copy(radii, radii + 4, m_radii);
        m_smoothing = smoothing;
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
        if (m_smoothing > 0.0) {
            return smoothed(a, b, c, d);
        }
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

    /* The outline with corners that ease into its sides, as a run of short
     * straight lines: the curve is `solium_effects::corner`'s. */
    QPainterPath smoothed(qreal a, qreal b, qreal c, qreal d) const
    {
        constexpr int steps = 64;
        const qreal w = m_size.width(), h = m_size.height();
        QPainterPath path;
        bool begun = false;
        const auto to = [&](const QPointF &at) {
            if (begun) {
                path.lineTo(at);
            } else {
                path.moveTo(at);
                begun = true;
            }
        };
        /* The corner of radius `r` at `at`, `out` the way out of it, as the
         * superellipse `(x/ax)^nx + (y/ay)^ny = 1` about the point `(ax, ay)`
         * in from it: from its side along x to the one along y when
         * `across_first`. */
        const auto corner = [&](qreal r, QPointF at, QPointF out, bool across_first) {
            if (r <= 0.0) {
                to(at);
                return;
            }
            const qreal ax = solium_corner_reach(r, m_smoothing, w / 2.0);
            const qreal ay = solium_corner_reach(r, m_smoothing, h / 2.0);
            const qreal nx = solium_corner_power(r, ax), ny = solium_corner_power(r, ay);
            const QPointF centre(at.x() - out.x() * ax, at.y() - out.y() * ay);
            for (int step = 0; step <= steps; ++step) {
                const qreal turned = M_PI_2 * (across_first ? step : steps - step) / steps;
                const qreal x = ax * std::pow(std::max(std::sin(turned), 0.0), 2.0 / nx);
                const qreal y = ay * std::pow(std::max(std::cos(turned), 0.0), 2.0 / ny);
                to(centre + QPointF(x * out.x(), y * out.y()));
            }
        };
        corner(b, QPointF(w, 0.0), QPointF(1.0, -1.0), true);
        corner(c, QPointF(w, h), QPointF(1.0, 1.0), false);
        corner(d, QPointF(0.0, h), QPointF(-1.0, 1.0), true);
        corner(a, QPointF(0.0, 0.0), QPointF(-1.0, -1.0), false);
        path.closeSubpath();
        return path;
    }

    void draw(const RenderState *state, QOpenGLContext *context)
    {
        SoliumRounded hole;
        hole.size = m_size;
        std::copy(m_radii, m_radii + 4, hole.radii);
        hole.smoothing = m_smoothing;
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
    double m_smoothing = 0.0;
};

/* The item's own `Solium`, made when it is first asked for. */
SoliumAttached *attached(QObject *item)
{
    return qobject_cast<SoliumAttached *>(
        qmlAttachedPropertiesObject<SoliumAttachedType>(item, true));
}

} // namespace

/* What an item is lent, in Qt's own context: the few buffers the compositor
 * draws the picture into in turn, each imported once, and the one it is in
 * now. It lives with the scene graph and is used only while a scene is drawn,
 * when Qt's context is the current one. */
class SoliumLentProvider : public QSGTextureProvider
{
public:
    ~SoliumLentProvider() override { clear(); }

    /* Let go of what it holds. */
    void clear()
    {
        const QList<Held> held = std::exchange(m_held, {});
        if (!held.isEmpty()) {
            emit textureChanged();
        }
        for (const Held &each : held) {
            release(each);
        }
    }

    QSGTexture *texture() const override
    {
        return m_held.isEmpty() ? nullptr : m_held.last().texture;
    }

    /* Read what is lent, and close what came with it. */
    void take(QQuickWindow *window, SoliumLent &lent)
    {
        if (lent.fd < 0) {
            return;
        }
        const EGLDisplay display = eglGetCurrentDisplay();
        QOpenGLContext *context = QOpenGLContext::currentContext();
        if (display == EGL_NO_DISPLAY || context == nullptr) {
            return; /* Not now: it is still lent the next time. */
        }
        wait(display, lent.fence);
        lent.fence = -1;
        const auto known = std::find_if(m_held.begin(), m_held.end(), [&](const Held &each) {
            return each.number == lent.number;
        });
        if (known != m_held.end()) {
            const Held held = *known;
            m_held.erase(known);
            m_held.append(held);
        } else if (Held held = import(window, context, display, lent); held.texture != nullptr) {
            m_held.append(held);
            /* The compositor has no more than two at once. */
            while (m_held.size() > 2) {
                release(m_held.takeFirst());
            }
        }
        ::close(lent.fd);
        lent.fd = -1;
        emit textureChanged();
    }

private:
    struct Held
    {
        unsigned long long number = 0;
        EGLDisplay display = EGL_NO_DISPLAY;
        EGLImageKHR image = EGL_NO_IMAGE_KHR;
        GLuint name = 0;
        QSGTexture *texture = nullptr;
    };

    template<typename F> static F entry(const char *name)
    {
        return reinterpret_cast<F>(eglGetProcAddress(name));
    }

    /* On the GPU where it can be, as the picture is drawn by another context. */
    static void wait(EGLDisplay display, int fence)
    {
        if (fence < 0) {
            return;
        }
        static const auto create = entry<PFNEGLCREATESYNCKHRPROC>("eglCreateSyncKHR");
        static const auto wait_for = entry<PFNEGLWAITSYNCKHRPROC>("eglWaitSyncKHR");
        static const auto destroy = entry<PFNEGLDESTROYSYNCKHRPROC>("eglDestroySyncKHR");
        const EGLint attribs[] = {EGL_SYNC_NATIVE_FENCE_FD_ANDROID, fence, EGL_NONE};
        const EGLSyncKHR sync = create != nullptr && wait_for != nullptr && destroy != nullptr
            ? create(display, EGL_SYNC_NATIVE_FENCE_ANDROID, attribs)
            : EGL_NO_SYNC_KHR;
        if (sync == EGL_NO_SYNC_KHR) {
            ::close(fence); /* The sync takes it, and there is none. */
            return;
        }
        wait_for(display, sync, 0);
        destroy(display, sync);
    }

    static Held import(QQuickWindow *window, QOpenGLContext *context, EGLDisplay display,
                       const SoliumLent &lent)
    {
        using Target = void (*)(GLenum, EGLImageKHR);
        static const auto create = entry<PFNEGLCREATEIMAGEKHRPROC>("eglCreateImageKHR");
        static const auto target = entry<Target>("glEGLImageTargetTexture2DOES");
        constexpr unsigned long long unknown = 0x00ffffffffffffffULL;
        EGLint attribs[] = {
            EGL_WIDTH, lent.width,
            EGL_HEIGHT, lent.height,
            EGL_LINUX_DRM_FOURCC_EXT, static_cast<EGLint>(lent.fourcc),
            EGL_DMA_BUF_PLANE0_FD_EXT, lent.fd,
            EGL_DMA_BUF_PLANE0_OFFSET_EXT, 0,
            EGL_DMA_BUF_PLANE0_PITCH_EXT, lent.stride,
            EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT, static_cast<EGLint>(lent.modifier & 0xffffffffULL),
            EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT, static_cast<EGLint>(lent.modifier >> 32),
            EGL_NONE,
        };
        if (lent.modifier == unknown) {
            attribs[12] = EGL_NONE;
        }
        Held held;
        if (create == nullptr || target == nullptr) {
            return held;
        }
        held.number = lent.number;
        held.display = display;
        held.image = create(display, EGL_NO_CONTEXT, EGL_LINUX_DMA_BUF_EXT, nullptr, attribs);
        if (held.image == EGL_NO_IMAGE_KHR) {
            qWarning("Thumbnail: the picture could not be imported: 0x%x", eglGetError());
            return held;
        }
        QOpenGLFunctions *gl = context->functions();
        gl->glGenTextures(1, &held.name);
        gl->glBindTexture(GL_TEXTURE_2D, held.name);
        target(GL_TEXTURE_2D, held.image);
        for (const auto &[name, value] : {std::pair{GL_TEXTURE_MIN_FILTER, GL_LINEAR},
                                          std::pair{GL_TEXTURE_MAG_FILTER, GL_LINEAR},
                                          std::pair{GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE},
                                          std::pair{GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE}}) {
            gl->glTexParameteri(GL_TEXTURE_2D, name, value);
        }
        gl->glBindTexture(GL_TEXTURE_2D, 0);
        held.texture = QNativeInterface::QSGOpenGLTexture::fromNative(
            held.name, window, QSize(lent.width, lent.height),
            QQuickWindow::TextureHasAlphaChannel);
        if (held.texture != nullptr) {
            held.texture->setFiltering(QSGTexture::Linear);
        } else {
            release(held);
        }
        return held;
    }

    static void release(const Held &held)
    {
        static const auto destroy = entry<PFNEGLDESTROYIMAGEKHRPROC>("eglDestroyImageKHR");
        delete held.texture;
        if (QOpenGLContext *context = QOpenGLContext::currentContext();
            context != nullptr && held.name != 0) {
            context->functions()->glDeleteTextures(1, &held.name);
        }
        if (destroy != nullptr && held.image != EGL_NO_IMAGE_KHR) {
            destroy(held.display, held.image);
        }
    }

    QList<Held> m_held;
};

namespace {

/* Empties it where the scene graph is at hand. */
class LetGo : public QRunnable
{
public:
    explicit LetGo(SoliumLentProvider *provider) : m_provider(provider) {}
    void run() override
    {
        if (m_provider != nullptr) {
            m_provider->clear();
        }
    }

private:
    QPointer<SoliumLentProvider> m_provider;
};

} // namespace

SoliumThumbnail::~SoliumThumbnail()
{
    m_ready = m_closed = false;
    releaseResources();
}

/* Without a picture: what was lent and not read is closed, and what was read
 * is let go of when the scene is next drawn. */
void SoliumThumbnail::drop()
{
    for (int *each : {&m_lent.fd, &m_lent.fence}) {
        if (*each >= 0) {
            ::close(*each);
        }
        *each = -1;
    }
    if (m_ready || m_closed) {
        m_ready = m_closed = false;
        /* Read again, as it is to be lent it anew. */
        if (SoliumAttached *own = attached(this)) {
            own->readAgain();
        }
        emit readyChanged();
    }
    if (m_provider == nullptr) {
        return;
    }
    if (QQuickWindow *window = QQuickItem::window()) {
        window->scheduleRenderJob(new LetGo(m_provider), QQuickWindow::BeforeSynchronizingStage);
    }
}

/* The provider itself is the window's from then on, empty: Qt Quick 3D's
 * `Texture` keeps its address and asks it in every frame, for as long as
 * nothing makes that texture look for its item again. */
void SoliumThumbnail::releaseResources()
{
    drop();
    m_provider = nullptr;
}

void SoliumThumbnail::setTexture(bool texture)
{
    if (texture != m_texture) {
        m_texture = texture;
        if (!texture) {
            drop();
        }
        if (SoliumAttached *own = attached(this)) {
            own->readAgain();
        }
        update();
        emit textureChanged();
    }
}

bool SoliumThumbnail::isLent() const
{
    return m_texture && QQuickItem::window() != nullptr
        && QQuickItem::window()->rendererInterface()->graphicsApi()
            == QSGRendererInterface::OpenGL;
}

void SoliumThumbnail::lend(const SoliumLent &lent)
{
    for (const int each : {m_lent.fd, m_lent.fence}) {
        if (each >= 0) {
            ::close(each);
        }
    }
    m_lent = lent;
    m_lent.fd = ::dup(lent.fd);
    update();
    if (!m_ready) {
        m_ready = true;
        if (SoliumAttached *own = attached(this)) {
            own->readAgain();
        }
        emit readyChanged();
    }
    /* One that is not drawn itself is not asked for its node, and what draws
     * it asks for its texture only when told. */
    if (m_provider != nullptr) {
        emit m_provider->textureChanged();
    }
}

bool SoliumThumbnail::isTextureProvider() const
{
    return m_texture || QQuickItem::isTextureProvider();
}

SoliumLentProvider *SoliumThumbnail::provider() const
{
    if (m_provider == nullptr) {
        m_provider = new SoliumLentProvider;
        m_provider->setParent(QQuickItem::window());
    }
    /* The one place it is read, whoever asks first in this frame. */
    m_provider->take(QQuickItem::window(), const_cast<SoliumThumbnail *>(this)->m_lent);
    return m_provider;
}

QSGTextureProvider *SoliumThumbnail::textureProvider() const
{
    /* Under a `layer` it is the layer's, which has this item in it. */
    return QQuickItem::isTextureProvider() || !m_texture ? QQuickItem::textureProvider()
                                                         : provider();
}

SoliumThumbnail::SoliumThumbnail(QQuickItem *parent) : QQuickItem(parent)
{
    setFlag(ItemHasContents);
}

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
        update();
        again();
        emit partChanged();
    }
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
        drop();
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

void SoliumThumbnail::setShown(bool shown, const QRectF &place, bool closed)
{
    if (!shown && closed && m_ready && isLent()) {
        /* As it was, where it was, for as long as the scene wants it. */
        m_shown = false;
        m_closed = true;
        emit shownChanged();
        emit readyChanged();
        return;
    }
    if (place != m_place) {
        m_place = place;
        setImplicitSize(place.width(), place.height());
        emit sourceChanged();
    }
    if (shown != m_shown) {
        m_shown = shown;
        if (!shown) {
            drop();
        }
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
        connect(own, &SoliumAttached::smoothingChanged, this, &QQuickItem::update);
    }
    say();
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
    auto *image = dynamic_cast<QSGImageNode *>(node);
    if (isLent()) {
        QSGTexture *texture = provider()->texture();
        if ((!m_shown && !m_closed) || texture == nullptr || width() <= 0.0 || height() <= 0.0) {
            delete node;
            return nullptr;
        }
        if (image == nullptr) {
            delete node;
            image = QQuickItem::window()->createImageNode();
            image->setFiltering(QSGTexture::Linear);
        }
        const QSizeF all = texture->textureSize();
        const QSizeF of = m_place.size();
        QRectF part(QPointF(0.0, 0.0), all);
        if (!m_source.isEmpty() && !of.isEmpty()) {
            const qreal x = all.width() / of.width(), y = all.height() / of.height();
            part = QRectF(m_source.x() * x, m_source.y() * y, m_source.width() * x,
                          m_source.height() * y);
        } else if (m_covers) {
            const qreal most = std::max(width() / all.width(), height() / all.height());
            const QSizeF seen(width() / most, height() / most);
            part = QRectF(QPointF((all.width() - seen.width()) / 2.0, 0.0), seen);
        }
        image->setTexture(texture);
        image->setSourceRect(part);
        image->setRect(QRectF(0.0, 0.0, width(), height()));
        image->markDirty(QSGNode::DirtyMaterial);
        return image;
    }
    if (image != nullptr) {
        delete node;
        node = nullptr;
    }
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
    if (hole->set(QSizeF(width(), height()), radii, solium_region_smoothing(this))) {
        hole->markDirty(QSGNode::DirtyMaterial);
    }
    return hole;
}
