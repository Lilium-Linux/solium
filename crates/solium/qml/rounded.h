#ifndef SOLIUM_QML_ROUNDED_H
#define SOLIUM_QML_ROUNDED_H

#include <QtCore/QRectF>

class QOpenGLContext;
class QQuickWindow;
class QSGRenderNode;
class QMatrix4x4;

/* A rounded rectangle drawn by hand in Qt's GL context, its edge smoothed a
 * target pixel wide: a hole taken out of what is under it (`thumbnail.cpp`),
 * or a picture cut to it (`morph.cpp`). */
struct SoliumRounded
{
    QSizeF size;
    /* Top-left, top-right, bottom-right, bottom-left. */
    double radii[4] = {0.0, 0.0, 0.0, 0.0};
    /* How far its corners ease into its sides, 0 to 1. */
    double smoothing = 0.0;
    double opacity = 1.0;
    /* The GL texture drawn in it, premultiplied; 0 for a hole. */
    unsigned int texture = 0;
    /* Where the whole texture lies, in the rectangle's own pixels, and the
     * part of it that is the picture. */
    QRectF lies;
    QRectF part = QRectF(0.0, 0.0, 1.0, 1.0);
};

/* Draw it from a render node's `render`; false when it cannot be, said once. */
bool solium_rounded_draw(const SoliumRounded &rounded, const QMatrix4x4 &projection,
                         const QMatrix4x4 &place, const QRect *scissor, const int *stencil,
                         double pixel_ratio, QOpenGLContext *context);

#endif /* SOLIUM_QML_ROUNDED_H */
