#ifndef SOLIUM_QML_THUMBNAIL_H
#define SOLIUM_QML_THUMBNAIL_H

#include <QtCore/QString>
#include <QtGui/QColor>
#include <QtQuick/QQuickItem>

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
    /* Whether there is a picture: false for a window that is gone or is kept
     * private, so a scene shows something else in its place. */
    Q_PROPERTY(bool shown READ isShown NOTIFY shownChanged)
    /* What it is a picture of, in logical pixels, and the item's implicit
     * size; 0 while nothing is shown. */
    Q_PROPERTY(qreal sourceWidth READ implicitWidth NOTIFY sourceChanged)
    Q_PROPERTY(qreal sourceHeight READ implicitHeight NOTIFY sourceChanged)
public:
    explicit SoliumThumbnail(QQuickItem *parent = nullptr);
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
    /* What the compositor found, before the scene is drawn in this frame. */
    void setShown(bool shown, qreal width, qreal height);

signals:
    void subjectChanged();
    void radiusChanged();
    void colorChanged();
    void shownChanged();
    void sourceChanged();

protected:
    QSGNode *updatePaintNode(QSGNode *node, UpdatePaintNodeData *data) override;
    void componentComplete() override;
    void itemChange(ItemChange change, const ItemChangeData &data) override;
    void geometryChange(const QRectF &now, const QRectF &before) override;

private:
    void say();
    int m_window = 0;
    QString m_monitor;
    QString m_workspace;
    qreal m_radius = 0.0;
    QColor m_color = Qt::transparent;
    bool m_shown = false;
};

#endif /* SOLIUM_QML_THUMBNAIL_H */
