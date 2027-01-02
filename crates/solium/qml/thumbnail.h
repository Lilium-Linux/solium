#ifndef SOLIUM_QML_THUMBNAIL_H
#define SOLIUM_QML_THUMBNAIL_H

#include <QtCore/QRectF>
#include <QtCore/QByteArray>
#include <QtCore/QString>
#include <QtCore/QUrl>
#include <QtCore/QVariantList>
#include <QtGui/QColor>
#include <QtQuick/QQuickItem>

#include <memory>

class QQuickPixmap;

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
    /* A picture to look for in the window: a cover in the window of what plays
     * it, an icon in a page. `found` is where it is, in the window's logical
     * pixels, the most alike first, and empty while it is not there. It is
     * looked for beside the frames and never in one, so it is there some
     * frames after it was asked for; again when the window has drawn, at most
     * every `findEvery` milliseconds, and less often while it is not found. */
    Q_PROPERTY(QUrl find READ find WRITE setFind NOTIFY findChanged)
    Q_PROPERTY(int findEvery READ findEvery WRITE setFindEvery NOTIFY findChanged)
    Q_PROPERTY(QVariantList found READ found NOTIFY foundChanged)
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
    QUrl find() const { return m_find; }
    void setFind(const QUrl &find);
    int findEvery() const { return m_find_every; }
    void setFindEvery(int every);
    QVariantList found() const { return m_found; }
    void setFound(const QVariantList &found);
    /* The picture looked for, as 32 by 32 pixels of red, green and blue, and
     * how many times it has changed; empty while there is none. */
    const QByteArray &sought() const { return m_sought; }
    unsigned long long soughtRevision() const { return m_sought_revision; }
    QRectF place() const { return m_place; }
    /* What the compositor found, before the scene is drawn in this frame. */
    void setShown(bool shown, const QRectF &place);

signals:
    void subjectChanged();
    void radiusChanged();
    void colorChanged();
    void fitChanged();
    void partChanged();
    void findChanged();
    void foundChanged();
    void insteadChanged();
    void shownChanged();
    void sourceChanged();

protected:
    QSGNode *updatePaintNode(QSGNode *node, UpdatePaintNodeData *data) override;
    void componentComplete() override;
    void itemChange(ItemChange change, const ItemChangeData &data) override;
    void geometryChange(const QRectF &now, const QRectF &before) override;

private:
    void say();
    void again();
    void load();
    Q_SLOT void loaded();
    void seek(const QByteArray &sought);
    QRectF m_source;
    QUrl m_find;
    int m_find_every = 1000;
    QVariantList m_found;
    QByteArray m_sought;
    unsigned long long m_sought_revision = 0;
    std::unique_ptr<QQuickPixmap> m_picture;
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
