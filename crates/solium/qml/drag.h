/*
 * What an application drags, as a scene reads it: `Solium.drag`.
 *
 * The compositor publishes it when it changes: the state the drag is in, what
 * would be done with it, the types it is offered as, whether it has an icon
 * and how big that is, and, while one of `drag.scene`'s is configured, how
 * fast it goes and how far it is through its going. What is dragged is never
 * here: the compositor does not read it. Every object of every scene reads
 * the same values, and they are read-only.
 * `qml::drag::tests::a_published_drag_reaches_solium_drag`.
 *
 * Neither type takes a name in the URI (Ruling 1a): `SoliumDrag` is
 * anonymous, reached only as `Solium.drag`, and the state behind it is not
 * registered at all.
 */
#ifndef SOLIUM_QML_DRAG_H
#define SOLIUM_QML_DRAG_H

#include <QtCore/QObject>
#include <QtCore/QPointF>
#include <QtCore/QString>
#include <QtCore/QStringList>

class QJsonObject;

/* `Solium.drag`: one for the process, whoever asks. */
class SoliumDrag : public QObject
{
    Q_OBJECT
    /* "none" with no drag; "carrying", over nothing that has answered;
     * "accepts" and "refuses", over something that would take it or not;
     * "dropping" and "returning", let go and on its way out. */
    Q_PROPERTY(QString state READ state NOTIFY stateChanged)
    /* What would be done with it: "none", "copy", "move" or "ask". */
    Q_PROPERTY(QString action READ action NOTIFY actionChanged)
    /* The types it is offered as. */
    Q_PROPERTY(QStringList mimeTypes READ mimeTypes NOTIFY mimeTypesChanged)
    /* Whether the application gave it an icon. */
    Q_PROPERTY(bool icon READ icon NOTIFY iconChanged)
    /* The icon's own size in logical pixels, or the box of a drag without
     * one, and how far a scene of `drag.scene`'s reaches past it on every
     * side: the icon is at (margin, margin) in one. */
    Q_PROPERTY(double width READ width NOTIFY widthChanged)
    Q_PROPERTY(double height READ height NOTIFY heightChanged)
    Q_PROPERTY(double margin READ margin NOTIFY marginChanged)
    /* How fast it goes, in logical pixels a second, along x and along y. */
    Q_PROPERTY(QPointF velocity READ velocity NOTIFY velocityChanged)
    /* How far it is through being picked up, or through its going: 0 to 1,
     * and 1 while it is carried. */
    Q_PROPERTY(double progress READ progress NOTIFY progressChanged)
public:
    using QObject::QObject;
    QString state() const { return m_state; }
    QString action() const { return m_action; }
    QStringList mimeTypes() const { return m_mime_types; }
    bool icon() const { return m_icon; }
    double width() const { return m_width; }
    double height() const { return m_height; }
    double margin() const { return m_margin; }
    QPointF velocity() const { return m_velocity; }
    double progress() const { return m_progress; }

    /* Every value first, then each notification, so a binding that reads two
     * of them sees both new.
     * `qml::drag::tests::a_published_drag_reaches_solium_drag`. */
    void publish(const QJsonObject &next);

signals:
    void stateChanged();
    void actionChanged();
    void mimeTypesChanged();
    void iconChanged();
    void widthChanged();
    void heightChanged();
    void marginChanged();
    void velocityChanged();
    void progressChanged();

private:
    QString m_state = QStringLiteral("none");
    QString m_action = QStringLiteral("none");
    QStringList m_mime_types;
    bool m_icon = false;
    double m_width = 0.0;
    double m_height = 0.0;
    double m_margin = 0.0;
    QPointF m_velocity;
    double m_progress = 1.0;
};

/* The one instance, made on first ask and never freed. */
SoliumDrag *solium_drag();

#endif /* SOLIUM_QML_DRAG_H */
