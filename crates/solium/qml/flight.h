#ifndef SOLIUM_QML_FLIGHT_H
#define SOLIUM_QML_FLIGHT_H

#include <QtCore/QByteArray>
#include <QtCore/QSize>
#include <QtCore/QStringList>

/* A scene's share of a window that comes out of one of its items, or goes
 * back into it, and of a window that is a scene itself: the compositor draws
 * the thing on its way, above every scene, and here the item, and each part
 * both ends name, is drawn once, live, at its own size, under the scene's own
 * picture and not in its own place. Which is where the compositor takes it
 * from, so nothing is copied and nothing waits a frame.
 * `qml::flight::tests::a_lifted_item_is_drawn_under_the_scene_and_not_in_it`. */

struct SoliumHosting;

/* One item lifted out of its scene. */
struct SoliumQmlLifted
{
    /* The part it is, and nothing for the end itself. */
    char part[48];
    /* Where it is drawn in its scene, in logical pixels: x, y, w and h. */
    double rect[4];
    /* Where its picture is in the scene's own, in device pixels, and where in
     * the picture `rect` begins. */
    double tile[4];
    double inner[2];
    /* Top-left first and clockwise, in logical pixels. */
    double radii[4];
    /* Its `Solium.smoothing`. */
    double smoothing;
    /* What a `Rectangle` is filled with, premultiplied. */
    double fill[4];
    double opacity;
    /* 0 covers, 1 starts, 2 stretches. */
    int fit;
};

/* Whether the thing `name` is at an item of the scene that is there to be
 * seen, always for a scene that is a window and asked with no name; and the
 * names of the parts in it, a line each. */
int solium_flight_parts(SoliumHosting *hosting, const QString &name, QByteArray &names);

/* Lift the end `name` and the `parts` in it, or a window's `parts` alone.
 * `scene` is the scene's size in device pixels, and `strip` how much more of
 * them it needs under it. */
int solium_flight_lift(SoliumHosting *hosting, const QString &name, const QStringList &parts,
                       QSize scene, double scale, SoliumQmlLifted *out, int most, int *strip);

/* Everything back in its own place. */
void solium_flight_put_back(SoliumHosting *hosting);

#endif /* SOLIUM_QML_FLIGHT_H */
