#include <QtCore/QString>

#include "rounded.h"

#include <QtCore/QHash>
#include <QtCore/QRect>
#include <QtCore/QVarLengthArray>
#include <QtGui/QMatrix4x4>
#include <QtGui/QOpenGLContext>
#include <QtGui/QOpenGLFunctions>
#include <QtGui/QTransform>

#include <algorithm>
#include <cmath>

/* The corner curve every shader is joined with, from the Rust side (qml.rs). */
extern "C" const char *solium_corner_glsl(void);

namespace {

/* What it is drawn with in Qt's context: one program and one buffer for
 * each context there is, gone with it. */
struct Punch
{
    GLuint program = 0;
    GLuint buffer = 0;
    GLint matrix = -1;
    GLint size = -1;
    GLint radii = -1;
    GLint smoothing = -1;
    GLint zoom = -1;
    GLint opacity = -1;
    GLint lies = -1;
    GLint part = -1;
    GLint picture = -1;
    GLint textured = -1;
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
const char *const kHead = "precision highp float;\n";
const char *const kFragment = R"(
uniform float smoothing;
uniform vec2 size;
uniform vec4 radii;
uniform float zoom;
uniform float opacity;
uniform vec4 lies;
uniform vec4 part;
uniform sampler2D picture;
uniform float textured;
varying highp vec2 px;
void main() {
    vec2 middle = size * 0.5;
    vec2 at = px - middle;
    float r = at.x < 0.0 ? (at.y < 0.0 ? radii.x : radii.w) : (at.y < 0.0 ? radii.y : radii.z);
    r = min(r, min(middle.x, middle.y));
    float away = solium_rounded(at, middle, r, smoothing);
    float inside = clamp(0.5 - away * zoom, 0.0, 1.0) * opacity;
    vec2 in_it = clamp((px - lies.xy) / lies.zw, 0.0, 1.0);
    vec4 shown = textured > 0.5 ? texture2D(picture, part.xy + in_it * part.zw) : vec4(1.0);
    gl_FragColor = shown * inside;
}
)";

GLuint shader_of(QOpenGLFunctions *gl, GLenum kind, QVarLengthArray<const char *, 3> sources)
{
    const GLuint shader = gl->glCreateShader(kind);
    gl->glShaderSource(shader, GLsizei(sources.size()), sources.data(), nullptr);
    gl->glCompileShader(shader);
    return shader;
}

/* The context's own, made when one is first drawn in it; null when it does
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
    const GLuint vertex = shader_of(gl, GL_VERTEX_SHADER, {kVertex});
    const GLuint fragment = shader_of(gl, GL_FRAGMENT_SHADER,
                                      {kHead, solium_corner_glsl(), kFragment});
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
        qWarning("a thumbnail or a morph cannot be drawn: the program did not link");
        gl->glDeleteProgram(program);
    } else {
        made.program = program;
        made.matrix = gl->glGetUniformLocation(program, "matrix");
        made.size = gl->glGetUniformLocation(program, "size");
        made.radii = gl->glGetUniformLocation(program, "radii");
        made.smoothing = gl->glGetUniformLocation(program, "smoothing");
        made.zoom = gl->glGetUniformLocation(program, "zoom");
        made.opacity = gl->glGetUniformLocation(program, "opacity");
        made.lies = gl->glGetUniformLocation(program, "lies");
        made.part = gl->glGetUniformLocation(program, "part");
        made.picture = gl->glGetUniformLocation(program, "picture");
        made.textured = gl->glGetUniformLocation(program, "textured");
        gl->glGenBuffers(1, &made.buffer);
    }
    /* Its names go with it, and another context may be given its address. */
    QObject::connect(context, &QOpenGLContext::aboutToBeDestroyed,
                     [context] { held.remove(context); });
    const auto kept = held.insert(context, made);
    return kept->program != 0 ? &*kept : nullptr;
}

} // namespace

bool solium_rounded_draw(const SoliumRounded &rounded, const QMatrix4x4 &projection,
                         const QMatrix4x4 &place, const QRect *scissor, const int *stencil,
                         double pixel_ratio, QOpenGLContext *context)
{
    const Punch *punch = punch_of(context);
    if (punch == nullptr) {
        return false;
    }
    QOpenGLFunctions *gl = context->functions();
    const QMatrix4x4 whole = projection * place;
    const QTransform flat = place.toTransform();
    const double zoom = std::hypot(flat.m11(), flat.m12()) * pixel_ratio;
    /* A pixel round it, for the edge a turned one is smoothed over. */
    const GLfloat out = GLfloat(1.0 / std::max(zoom, 1e-3));
    const GLfloat w = GLfloat(rounded.size.width()), h = GLfloat(rounded.size.height());
    const GLfloat corners[] = {-out, -out, w + out, -out, -out, h + out, w + out, h + out};

    gl->glUseProgram(punch->program);
    gl->glUniformMatrix4fv(punch->matrix, 1, GL_FALSE, whole.constData());
    gl->glUniform2f(punch->size, w, h);
    gl->glUniform4f(punch->radii, GLfloat(rounded.radii[0]), GLfloat(rounded.radii[1]),
                    GLfloat(rounded.radii[2]), GLfloat(rounded.radii[3]));
    gl->glUniform1f(punch->smoothing, GLfloat(rounded.smoothing));
    gl->glUniform1f(punch->zoom, GLfloat(zoom));
    gl->glUniform1f(punch->opacity, GLfloat(rounded.opacity));
    const bool textured = rounded.texture != 0;
    gl->glUniform1f(punch->textured, textured ? 1.0F : 0.0F);
    const QRectF &lies = rounded.lies;
    gl->glUniform4f(punch->lies, GLfloat(lies.x()), GLfloat(lies.y()),
                    GLfloat(std::max(lies.width(), 1e-3)), GLfloat(std::max(lies.height(), 1e-3)));
    const QRectF &part = rounded.part;
    gl->glUniform4f(punch->part, GLfloat(part.x()), GLfloat(part.y()), GLfloat(part.width()),
                    GLfloat(part.height()));
    gl->glUniform1i(punch->picture, 0);
    gl->glActiveTexture(GL_TEXTURE0);
    gl->glBindTexture(GL_TEXTURE_2D, rounded.texture);
    gl->glDisable(GL_DEPTH_TEST);
    gl->glDisable(GL_CULL_FACE);
    gl->glColorMask(GL_TRUE, GL_TRUE, GL_TRUE, GL_TRUE);
    if (scissor != nullptr) {
        gl->glEnable(GL_SCISSOR_TEST);
        gl->glScissor(scissor->x(), scissor->y(), scissor->width(), scissor->height());
    } else {
        gl->glDisable(GL_SCISSOR_TEST);
    }
    if (stencil != nullptr) {
        gl->glEnable(GL_STENCIL_TEST);
        gl->glStencilFunc(GL_EQUAL, *stencil, 0xff);
        gl->glStencilOp(GL_KEEP, GL_KEEP, GL_KEEP);
    } else {
        gl->glDisable(GL_STENCIL_TEST);
    }
    gl->glEnable(GL_BLEND);
    gl->glBlendEquation(GL_FUNC_ADD);
    gl->glBlendFunc(textured ? GL_ONE : GL_ZERO, GL_ONE_MINUS_SRC_ALPHA);
    gl->glBindBuffer(GL_ARRAY_BUFFER, punch->buffer);
    gl->glBufferData(GL_ARRAY_BUFFER, sizeof(corners), corners, GL_STREAM_DRAW);
    gl->glEnableVertexAttribArray(0);
    gl->glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, nullptr);
    gl->glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
    gl->glDisableVertexAttribArray(0);
    gl->glBindBuffer(GL_ARRAY_BUFFER, 0);
    gl->glBindTexture(GL_TEXTURE_2D, 0);
    gl->glUseProgram(0);
    return true;
}
