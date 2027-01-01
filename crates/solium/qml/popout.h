#ifndef SOLIUM_QML_POPOUT_H
#define SOLIUM_QML_POPOUT_H

#include <QtCore/QObject>
#include <QtCore/QPointer>
#include <QtCore/QString>
#include <QtQml/QQmlComponent>
#include <QtQml/QQmlParserStatus>
#include <QtQuick/QQuickItem>

struct SoliumHosting;
struct SoliumQmlScene;

/* `Popout { open: ...; Menu { } }`: a scene of its own for what is in it, as
 * large as that is, which the compositor places beside an item of this scene
 * and over every window, whatever this scene's own bounds are. What is in it
 * is written in this scene and reads everything of it. */
class SoliumPopout : public QObject, public QQmlParserStatus
{
    Q_OBJECT
    Q_INTERFACES(QQmlParserStatus)
    Q_CLASSINFO("DefaultProperty", "content")
    Q_PROPERTY(QQmlComponent *content READ content WRITE setContent NOTIFY contentChanged)
    /* What it is beside; the item it is written in when it is not given. */
    Q_PROPERTY(QQuickItem *anchor READ anchor WRITE setAnchor NOTIFY anchorChanged)
    Q_PROPERTY(bool open READ isOpen WRITE setOpen NOTIFY openChanged)
    /* The side of the anchor it is on while there is room: "bottom", "top",
     * "left" or "right"; and where along that side: "start", "center" or
     * "end". */
    Q_PROPERTY(QString edge READ edge WRITE setEdge NOTIFY placeChanged)
    Q_PROPERTY(QString align READ align WRITE setAlign NOTIFY placeChanged)
    /* How far from the anchor, in pixels. */
    Q_PROPERTY(qreal gap READ gap WRITE setGap NOTIFY placeChanged)
    /* Whether it holds the pointer while it is open, as a `Grab` does: a press
     * outside it says `dismissed`. One in another popout has none of its own,
     * being inside that one's. */
    Q_PROPERTY(bool grab MEMBER m_grab NOTIFY placeChanged)
    /* The side it came to be on. */
    Q_PROPERTY(QString side READ side NOTIFY sideChanged)
    /* What is in it, while it is open. */
    Q_PROPERTY(QQuickItem *item READ item NOTIFY itemChanged)
public:
    explicit SoliumPopout(QObject *parent = nullptr) : QObject(parent) {}
    ~SoliumPopout() override;
    void classBegin() override {}
    void componentComplete() override;
    QQmlComponent *content() const { return m_content; }
    void setContent(QQmlComponent *content);
    QQuickItem *anchor() const;
    void setAnchor(QQuickItem *anchor);
    bool isOpen() const { return m_open; }
    void setOpen(bool open);
    QString edge() const { return m_edge; }
    void setEdge(const QString &edge);
    QString align() const { return m_align; }
    void setAlign(const QString &align);
    qreal gap() const { return m_gap; }
    void setGap(qreal gap);
    bool grab() const { return m_grab; }
    QString side() const { return m_side; }
    void setSide(const QString &side);
    QQuickItem *item() const { return m_item; }
    /* Its scene was built round `item`, or is going. */
    void setItem(QQuickItem *item);
    unsigned int id() const { return m_id; }
    /* Its own scene's hosting record is going. */
    void detach() { m_hosting = nullptr; }
    SoliumHosting *hosting() const { return m_hosting; }

signals:
    void contentChanged();
    void anchorChanged();
    void openChanged();
    void placeChanged();
    void sideChanged();
    void itemChanged();
    /* A press fell outside it. */
    void dismissed();

private:
    void ask();
    QPointer<QQmlComponent> m_content;
    QPointer<QQuickItem> m_anchor;
    QPointer<QQuickItem> m_item;
    bool m_open = false;
    bool m_grab = true;
    QString m_edge = QStringLiteral("bottom");
    QString m_align = QStringLiteral("start");
    qreal m_gap = 0.0;
    QString m_side = QStringLiteral("bottom");
    unsigned int m_id = 0;
    SoliumHosting *m_hosting = nullptr;
};

/* One open popout of a scene. */
struct SoliumQmlPopout
{
    /* No other popout of the process has it. */
    unsigned int id;
    /* Its anchor in its scene's logical pixels: x, y, width, height. */
    double anchor[4];
    /* 0 bottom, 1 top, 2 left, 3 right; 0 start, 1 center, 2 end. */
    int edge, align;
    double gap;
};

/* How many are open in the process. */
extern "C" int solium_qml_popouts_open(void);
/* The scene's open ones, at most `cap`; returns how many there are. */
extern "C" int solium_qml_scene_popouts(SoliumQmlScene *scene, SoliumQmlPopout *out, int cap);
/* The next scene built is what is in this popout. 0 for none. */
extern "C" void solium_qml_host_next_popout(unsigned int id);
/* Tell a popout which side it is on. */
extern "C" void solium_qml_popout_side(unsigned int id, int edge);

/* The open ones of a hosting record, for `solium_qml_scene_popouts`. */
int solium_popouts_read(const SoliumHosting *hosting, SoliumQmlPopout *out, int cap);
/* The popout with a number, or null. */
SoliumPopout *solium_popout(unsigned int id);

#endif /* SOLIUM_QML_POPOUT_H */
