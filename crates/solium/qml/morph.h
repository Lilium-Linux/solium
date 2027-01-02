#ifndef SOLIUM_QML_MORPH_H
#define SOLIUM_QML_MORPH_H

#include <QtCore/QList>
#include <QtCore/QString>
#include <QtCore/QObject>
#include <QtCore/QPointer>
#include <QtCore/QRectF>
#include <QtQuick/QQuickItem>

struct SoliumHosting;
struct SoliumQmlRegion;

/* One thing that is an item in one scene and an item in another: a clock in a
 * bar and the clock of a popup, a dock's icon and a launcher (#204, #205,
 * #206). The items with one `Solium.morph.name` on one monitor are its ends.
 * The thing is at the end that became active last, and when that changes it
 * goes there as one box, whose place, size, turn, corners, colour and opacity
 * go from the one end's to the other's while the two ends' pictures dissolve
 * inside it. Each scene draws its own end's picture in the box, live, so
 * nothing of one scene is copied into another, and neither end is drawn in
 * its own place while the box is drawn for it.
 */

/* `Solium.morph` of one item. */
class SoliumMorph : public QObject
{
    Q_OBJECT
    Q_PROPERTY(QString name READ name WRITE setName NOTIFY nameChanged)
    /* Whether the thing may be here; true when it is not given. */
    Q_PROPERTY(bool active READ active WRITE setActive NOTIFY activeChanged)
    /* Whether the item stays drawn, and takes input, while the thing is
     * elsewhere. */
    Q_PROPERTY(bool keep READ keep WRITE setKeep NOTIFY keepChanged)
    /* The spring that brings the thing here. */
    Q_PROPERTY(qreal stiffness MEMBER m_stiffness NOTIFY springChanged)
    Q_PROPERTY(qreal damping MEMBER m_damping NOTIFY springChanged)
    Q_PROPERTY(qreal mass MEMBER m_mass NOTIFY springChanged)
    /* How much of the thing is here, from 0 to 1. */
    Q_PROPERTY(qreal progress READ progress NOTIFY progressChanged)
    /* Whether it is on its way here or away. */
    Q_PROPERTY(bool flying READ flying NOTIFY flyingChanged)
    /* What the item is a part of the thing as, in an end or in a scene that
     * is a window: an item of each end with one `part` is one item that goes
     * from the one's place to the other's (flight.cpp). */
    Q_PROPERTY(QString part READ part WRITE setPart NOTIFY partChanged)
    /* How the part's picture lies in a place of another shape: "cover", over
     * all of it; "start", its height kept, from its left; "stretch". By what
     * the item is when it is not given: an image covers, a text starts, and
     * anything else stretches. */
    Q_PROPERTY(QString fit MEMBER m_fit NOTIFY partChanged)
public:
    SoliumMorph(QQuickItem *item, SoliumHosting *hosting);
    ~SoliumMorph() override;
    QString name() const { return m_name; }
    void setName(const QString &name);
    bool active() const { return m_active; }
    void setActive(bool active);
    bool keep() const { return m_keep; }
    void setKeep(bool keep);
    qreal progress() const { return m_progress; }
    bool flying() const { return m_flying; }
    QString part() const { return m_part; }
    void setPart(const QString &part);
    QString fit() const { return m_fit; }
    QQuickItem *item() const { return m_item; }
    SoliumHosting *hosting() const { return m_hosting; }

signals:
    void nameChanged();
    void activeChanged();
    void keepChanged();
    void springChanged();
    void progressChanged();
    void flyingChanged();
    void partChanged();

private:
    friend struct SoliumMorphs;
    QPointer<QQuickItem> m_item;
    /* Its scene's, which outlives the items but for the moment they go in:
     * told apart by `solium_morph_forget`. */
    SoliumHosting *m_hosting;
    QString m_name;
    QString m_part;
    QString m_fit;
    bool m_active = true;
    bool m_keep = false;
    /* As near as a spring comes to its end without passing it. */
    qreal m_stiffness = 300.0;
    qreal m_damping = 34.65;
    qreal m_mass = 1.0;
    qreal m_progress = 0.0;
    bool m_flying = false;
    /* When it last became active, by a counter that only goes up. */
    quint64 m_activated = 0;
    /* The flight as it is drawn in this end's scene, made when it is first
     * hidden or flown. */
    QPointer<QQuickItem> m_shot;
    /* Whether its item is left out of its own place. */
    bool m_hidden = false;
    /* What the item's `enabled` was before it was hidden. */
    bool m_was_enabled = true;
    bool m_disabled = false;
};

/* How far along a spring is: from `from` at `velocity` a second toward 1,
 * `seconds` later, and its speed then. The animation crate's (`qml/morph.rs`). */
extern "C" using SoliumQmlSpring = double (*)(double stiffness, double damping, double mass,
                                              double from, double velocity, double seconds,
                                              double *speed);
extern "C" void solium_qml_set_spring(SoliumQmlSpring spring);

/* Every flight a step on, `seconds` on the compositor's clock: after a
 * frame's tick has moved the items, before any scene's regions are read.
 * `qml::morph::tests::a_thing_goes_from_one_scene_to_the_other`. */
extern "C" void solium_qml_morphs_step(double seconds);

/* Whether anything is on its way, in the process or in the scene. */
bool solium_morphs_flying();
bool solium_morphs_flying_in(const SoliumHosting *hosting);

/* Whether the item is an end the thing is not at, or is flying to or from:
 * it takes no press.
 * `qml::morph::tests::an_end_the_thing_is_not_at_takes_no_press`. */
bool solium_morph_away(const QQuickItem *item);

/* Put a region of an end where the flight draws that end: the region's item
 * is the end or is in it. `own` says the region has a material.
 * `qml::morph::tests::a_material_goes_with_the_thing`. */
void solium_morph_region(QQuickItem *item, SoliumQmlRegion *region, double radii[4]);

/* The item the thing `name` is at in the scene, if it is at one there; and
 * every item of the scene that has a `Solium.morph`. */
SoliumMorph *solium_morph_holder(const SoliumHosting *hosting, const QString &name);
QList<SoliumMorph *> solium_morphs_of(const SoliumHosting *hosting);

/* A scene's hosting record is going. */
void solium_morph_forget(SoliumHosting *hosting);

#endif /* SOLIUM_QML_MORPH_H */
