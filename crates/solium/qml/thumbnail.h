#ifndef SOLIUM_QML_THUMBNAIL_H
#define SOLIUM_QML_THUMBNAIL_H

#include <QtCore/QRectF>
#include <QtCore/QString>
#include <QtGui/QColor>
#include <QtQuick/QQuickItem>

#include "region.h"

/* `Thumbnail { window; monitor; workspace; radius }`: a window, a monitor or
 * a workspace, live, at the item's size.
 *
 * The item draws nothing of it. The compositor keeps the picture and draws it
 * beneath the scene, where the item is this frame, and the item takes out of
 * its own scene what lies there, in its rounded shape at its opacity. So a
 * window that draws is drawn again in its thumbnails without Qt drawing
 * anything, and what the scene draws over the item is over the picture.
 * `qml::region::tests::a_thumbnail_is_a_hole_in_its_scene_while_it_is_shown`.
 */
class SoliumThumbnail : public QQuickItem
{
    Q_OBJECT
    /* A window's `id`; 0 for none. Over `monitor`, which is over
     * `workspace`, when more than one is given. */
    Q_PROPERTY(int window READ windowId WRITE setWindowId NOTIFY subjectChanged)
    /* A monitor's `name`. */
    Q_PROPERTY(QString monitor READ monitor WRITE setMonitor NOTIFY subjectChanged)
    /* A workspace's `id`. */
    Q_PROPERTY(QString workspace READ workspace WRITE setWorkspace NOTIFY subjectChanged)
    /* The corners the picture is cut to; `Solium.radius` for four of them. */
    Q_PROPERTY(qreal radius READ radius WRITE setRadius NOTIFY radiusChanged)
    /* What is under it where the picture is see-through, as a translucent
     * window is; the desktop under the scene when it is not given. */
    Q_PROPERTY(QColor color READ color WRITE setColor NOTIFY colorChanged)
    /* How a picture of another shape is laid in the item: `"stretch"`, all of
     * it, or `"cover"`, in its own shape from its top, with what is past the
     * item left out. */
    Q_PROPERTY(QString fit READ fit WRITE setFit NOTIFY fitChanged)
    /* The part of it the item shows, in the logical pixels of what it pictures;
     * all of it when empty. So an item can be a window seen closer, or what is
     * left of one as it closes round a thing that is in it. */
    Q_PROPERTY(QRectF source READ source WRITE setSource NOTIFY partChanged)
    /* Whether the scene draws the picture itself: the item is then a texture
     * provider, and a `ShaderEffect`, a `layer` or Qt Quick 3D's `Texture` has
     * the window by it, to draw on anything. It has it whether or not the item
     * is visible, as it may be drawn by another; and the picture is the one of
     * the frame before. Without a GPU the item is as without it. */
    Q_PROPERTY(bool texture READ texture WRITE setTexture NOTIFY textureChanged)
    /* Whether that texture is there to draw. What a scene makes of it is shown
     * by this, and the window it is there `instead` of goes in the same frame. */
    Q_PROPERTY(bool ready READ isReady NOTIFY readyChanged)
    /* Whether its window has closed while it was a texture: the last picture
     * of it stays for the scene to finish with, until the item has another
     * window, is no texture any more or goes. */
    Q_PROPERTY(bool closed READ isClosed NOTIFY readyChanged)
    /* Whether the item is here instead of the window: while it is drawn, the
     * window is drawn nowhere else and takes no press, and in the frame it is
     * not, the window is back where it is. So a window and what a scene makes
     * of it are one thing, and never two on the screen. Of a window only. */
    Q_PROPERTY(bool instead READ isInstead WRITE setInstead NOTIFY insteadChanged)
    /* Whether there is a picture: false for a window that is gone or is kept
     * private, so a scene shows something else in its place. */
    Q_PROPERTY(bool shown READ isShown NOTIFY shownChanged)
    /* What it is a picture of, in logical pixels, and the item's implicit
     * size; 0 while nothing is shown. */
    Q_PROPERTY(qreal sourceWidth READ implicitWidth NOTIFY sourceChanged)
    Q_PROPERTY(qreal sourceHeight READ implicitHeight NOTIFY sourceChanged)
    /* Where that is, in the scene's own coordinates: an item laid out there
     * covers it exactly. Empty while nothing is shown. */
    Q_PROPERTY(QRectF place READ place NOTIFY sourceChanged)
public:
    explicit SoliumThumbnail(QQuickItem *parent = nullptr);
    ~SoliumThumbnail() override;
    bool texture() const { return m_texture; }
    void setTexture(bool texture);
    /* Whether it is to be lent its picture: asked for, and on the GPU. */
    bool isLent() const;
    /* The picture as it is now, read when the scene is next drawn. */
    void lend(const SoliumLent &lent);
    bool isTextureProvider() const override;
    QSGTextureProvider *textureProvider() const override;
    int windowId() const { return m_window; }
    void setWindowId(int window);
    QString monitor() const { return m_monitor; }
    void setMonitor(const QString &monitor);
    QString workspace() const { return m_workspace; }
    void setWorkspace(const QString &workspace);
    qreal radius() const { return m_radius; }
    void setRadius(qreal radius);
    QColor color() const { return m_color; }
    void setColor(const QColor &color);
    bool isShown() const { return m_shown; }
    QString fit() const { return m_covers ? QStringLiteral("cover") : QStringLiteral("stretch"); }
    void setFit(const QString &fit);
    bool covers() const { return m_covers; }
    bool isInstead() const { return m_instead; }
    void setInstead(bool instead);
    QRectF source() const { return m_source; }
    void setSource(const QRectF &source);
    QRectF place() const { return m_place; }
    /* What the compositor found, before the scene is drawn in this frame. */
    void setShown(bool shown, const QRectF &place, bool closed = false);
    bool isReady() const { return m_ready; }
    bool isClosed() const { return m_closed; }

signals:
    void subjectChanged();
    void radiusChanged();
    void colorChanged();
    void fitChanged();
    void partChanged();
    void textureChanged();
    void readyChanged();
    void insteadChanged();
    void shownChanged();
    void sourceChanged();

protected:
    QSGNode *updatePaintNode(QSGNode *node, UpdatePaintNodeData *data) override;
    void componentComplete() override;
    void itemChange(ItemChange change, const ItemChangeData &data) override;
    void geometryChange(const QRectF &now, const QRectF &before) override;

    void releaseResources() override;

private:
    void drop();
    bool m_texture = false;
    bool m_ready = false;
    bool m_closed = false;
    /* What was lent and has not been read yet, and the scene graph's own of
     * it, made when it is first drawn and the window's. */
    SoliumLent m_lent{0, -1, 0, 0, 0, 0, 0, -1};
    mutable class SoliumLentProvider *m_provider = nullptr;
    SoliumLentProvider *provider() const;
    void say();
    void again();
    QRectF m_source;
    int m_window = 0;
    QString m_monitor;
    QString m_workspace;
    qreal m_radius = 0.0;
    QColor m_color = Qt::transparent;
    bool m_covers = false;
    bool m_instead = false;
    bool m_shown = false;
    QRectF m_place;
};

#endif /* SOLIUM_QML_THUMBNAIL_H */
