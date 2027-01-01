#include "thumbnail.h"

#include "attached.h"
#include "host.h"
#include "region.h"

#include <QtGui/QOpenGLContext>
#include <QtGui/QOpenGLFunctions>
#include <QtGui/QPainter>
#include <QtGui/QPainterPath>
#include <QtQml/qqml.h>
#include <QtQuick/QQuickWindow>
#include <QtQuick/QSGRenderNode>
#include <QtQuick/QSGRendererInterface>

#include <algorithm>
#include <cmath>

namespace {

/* What a hole is drawn with in Qt's context: one program and one buffer for
 * each context there is, gone with it. */
struct Punch
{
    GLuint program = 0;
    GLuint buffer = 0;
    GLint matrix = -1;
    GLint size = -1;
    GLint radii = -1;
    GLint zoom = -1;
    GLint opacity = -1;
};

const char *const kVertex = R"(
attribute highp vec2 at;
uniform highp mat4 matrix;
varying highp vec2 px;
void main() {
    px = at;
    gl_Position = matrix * vec4(at, 0.0, 1.0);
}
)";

/* The rounded rectangle the compositor cuts the picture to (`thumbnail.rs`),
 * in the item's pixels, `zoom` of the target's to each. */
const char *const kFragment = R"(
precision highp float;
uniform vec2 size;
uniform vec4 radii;
uniform float zoom;
uniform float opacity;
varying highp vec2 px;
void main() {
    vec2 middle = size * 0.5;
    vec2 at = px - middle;
    float r = at.x < 0.0 ? (at.y < 0.0 ? radii.x : radii.w) : (at.y < 0.0 ? radii.y : radii.z);
    r = min(r, min(middle.x, middle.y));
    vec2 p = abs(at) - (middle - vec2(r));
    float away = min(max(p.x, p.y), 0.0) + length(max(p, 0.0)) - r;
    gl_FragColor = vec4(clamp(0.5 - away * zoom, 0.0, 1.0) * opacity);
}
)";

GLuint shader_of(QOpenGLFunctions *gl, GLenum kind, const char *source)
{
    const GLuint shader = gl->glCreateShader(kind);
    gl->glShaderSource(shader, 1, &source, nullptr);
    gl->glCompileShader(shader);
    return shader;
}

/* The context's own, made when a hole is first drawn in it; null when it does
 * not link, said once. */
const Punch *punch_of(QOpenGLContext *context)
{
    static QHash<QOpenGLContext *, Punch> held;
    const auto found = held.constFind(context);
    if (found != held.constEnd()) {
        return found->program != 0 ? &*found : nullptr;
    }
    QOpenGLFunctions *gl = context->functions();
    Punch made;
    const GLuint vertex = shader_of(gl, GL_VERTEX_SHADER, kVertex);
    const GLuint fragment = shader_of(gl, GL_FRAGMENT_SHADER, kFragment);
    const GLuint program = gl->glCreateProgram();
    gl->glAttachShader(program, vertex);
    gl->glAttachShader(program, fragment);
    gl->glBindAttribLocation(program, 0, "at");
    gl->glLinkProgram(program);
    gl->glDeleteShader(vertex);
    gl->glDeleteShader(fragment);
    GLint linked = 0;
    gl->glGetProgramiv(program, GL_LINK_STATUS, &linked);
    if (linked == 0) {
        qWarning("a thumbnail's hole cannot be drawn: its program did not link");
        gl->glDeleteProgram(program);
    } else {
        made.program = program;
        made.matrix = gl->glGetUniformLocation(program, "matrix");
        made.size = gl->glGetUniformLocation(program, "size");
        made.radii = gl->glGetUniformLocation(program, "radii");
        made.zoom = gl->glGetUniformLocation(program, "zoom");
        made.opacity = gl->glGetUniformLocation(program, "opacity");
        gl->glGenBuffers(1, &made.buffer);
    }
    /* Its names go with it, and another context may be given its address. */
    QObject::connect(context, &QOpenGLContext::aboutToBeDestroyed,
                     [context] { held.remove(context); });
    const auto kept = held.insert(context, made);
    return kept->program != 0 ? &*kept : nullptr;
}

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
        const Punch *punch = punch_of(context);
        if (punch == nullptr) {
            return;
        }
        QOpenGLFunctions *gl = context->functions();
        const QMatrix4x4 whole = *state->projectionMatrix() * *matrix();
        const QTransform flat = matrix()->toTransform();
        const qreal zoom = std::hypot(flat.m11(), flat.m12()) * m_window->effectiveDevicePixelRatio();
        /* A pixel round it, for the edge a turned one is smoothed over. */
        const GLfloat out = GLfloat(1.0 / std::max(zoom, 1e-3));
        const GLfloat w = GLfloat(m_size.width()), h = GLfloat(m_size.height());
        const GLfloat corners[] = {-out, -out, w + out, -out, -out, h + out, w + out, h + out};

        gl->glUseProgram(punch->program);
        gl->glUniformMatrix4fv(punch->matrix, 1, GL_FALSE, whole.constData());
        gl->glUniform2f(punch->size, w, h);
        gl->glUniform4f(punch->radii, GLfloat(m_radii[0]), GLfloat(m_radii[1]),
                        GLfloat(m_radii[2]), GLfloat(m_radii[3]));
        gl->glUniform1f(punch->zoom, GLfloat(zoom));
        gl->glUniform1f(punch->opacity, GLfloat(inheritedOpacity()));
        gl->glDisable(GL_DEPTH_TEST);
        gl->glDisable(GL_CULL_FACE);
        gl->glColorMask(GL_TRUE, GL_TRUE, GL_TRUE, GL_TRUE);
        if (state->scissorEnabled()) {
            const QRect inside = state->scissorRect();
            gl->glEnable(GL_SCISSOR_TEST);
            gl->glScissor(inside.x(), inside.y(), inside.width(), inside.height());
        } else {
            gl->glDisable(GL_SCISSOR_TEST);
        }
        if (state->stencilEnabled()) {
            gl->glEnable(GL_STENCIL_TEST);
            gl->glStencilFunc(GL_EQUAL, state->stencilValue(), 0xff);
            gl->glStencilOp(GL_KEEP, GL_KEEP, GL_KEEP);
        } else {
            gl->glDisable(GL_STENCIL_TEST);
        }
        gl->glEnable(GL_BLEND);
        gl->glBlendEquation(GL_FUNC_ADD);
        gl->glBlendFunc(GL_ZERO, GL_ONE_MINUS_SRC_ALPHA);
        gl->glBindBuffer(GL_ARRAY_BUFFER, punch->buffer);
        gl->glBufferData(GL_ARRAY_BUFFER, sizeof(corners), corners, GL_STREAM_DRAW);
        gl->glEnableVertexAttribArray(0);
        gl->glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, nullptr);
        gl->glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
        gl->glDisableVertexAttribArray(0);
        gl->glBindBuffer(GL_ARRAY_BUFFER, 0);
        gl->glUseProgram(0);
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

void SoliumThumbnail::setShown(bool shown, qreal width, qreal height)
{
    if (width != implicitWidth() || height != implicitHeight()) {
        setImplicitSize(width, height);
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
