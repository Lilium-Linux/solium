#ifndef SOLIUM_QML_REGION_H
#define SOLIUM_QML_REGION_H

#include <QtCore/QString>
#include <QtCore/QByteArray>
#include <QtCore/QList>

struct SoliumQmlScene;

/* The regions of a hosted scene: the items the compositor draws something
 * for, each named by `Solium.region` or given a `Solium.material`, where they
 * are drawn this frame (#199). Read after the frame's tick has moved them and
 * the scene's items are polished, before the compositor resolves anything, so
 * what it draws for an item is never a frame behind it.
 */

/* One region. Coordinates are the scene's own, its logical pixels. */
struct SoliumQmlRegion
{
    /* No other item of the process has it. */
    unsigned int id;
    /* `Solium.region`, empty when it has none. */
    const char *name;
    /* `Solium.material` as JSON, `{"material": ...}`; empty when it has none.
     * Valid, as `name` is, until the scene's next read. */
    const char *material;
    /* How many times its material has changed. */
    unsigned long long material_revision;
    /* What the item is a picture of, `window:<id>`, `monitor:<name>` or
     * `workspace:<id>` (`thumbnail.h`); empty for none. */
    const char *picture;
    /* What is under a picture that is see-through: premultiplied red, green,
     * blue and alpha. */
    double picture_color[4];
    /* How opaque what the scene draws under a picture is, as far as the
     * `Rectangle`s the item is in say: 1 on an opaque card, 0 on none. */
    double picture_card;
    /* Whether the item is there instead of the window it pictures. */
    int picture_instead;
    /* Whether it keeps its own shape and covers the item. */
    int picture_covers;
    /* The part of what it pictures that it shows, in that one's logical
     * pixels: x, y, width, height; all of it when it has no size. */
    double picture_part[4];
    /* What is looked for in it, 32 by 32 pixels of red, green and blue, or
     * null; how many times that has changed; and how often, at most, it is
     * looked for again, in milliseconds. Valid as `name` is. */
    const unsigned char *picture_sought;
    unsigned long long picture_sought_revision;
    int picture_sought_every;
    /* The item's own size, before any transform. */
    double width, height;
    /* Its corners where it is drawn: top-left, top-right, bottom-right,
     * bottom-left, each x then y. */
    double corners[8];
    /* Its corner radii in its own pixels: top-left, top-right, bottom-right,
     * bottom-left. */
    double radii[4];
    /* Its opacity, its ancestors' included; 0 while it is not visible. */
    double opacity;
    /* Its own, its ancestors' left out. */
    double own_opacity;
    /* What its ancestors clip it to: x, y, width, height; only while
     * `clipped`. */
    double clip[4];
    int clipped;
};

/* The scene's regions: polish it and write at most `cap` to `out`, in the
 * order each first was one, when the scene changed since the last read;
 * return how many it has, which may be more than `cap`: ask again with room,
 * and `again` true, which reads whether or not anything changed. -1 when
 * nothing changed, for a scene with none that had none, and for one that is
 * not hosted or is not drawn.
 * `qml::region::tests::a_still_scene_is_not_asked_for_its_regions`. */
extern "C" int solium_qml_scene_read_regions(SoliumQmlScene *scene, SoliumQmlRegion *out, int cap,
                                             int again);
/* Say whether something is drawn behind the region's item:
 * `Solium.materialState`.
 * `qml::region::tests::an_item_is_told_whether_its_material_is_drawn`. */
extern "C" void solium_qml_scene_set_region_drawn(SoliumQmlScene *scene, unsigned int id,
                                                  int drawn);

/* Say whether the region's item, a `Thumbnail`, has a picture, and how large
 * what it pictures is and where in the scene, in logical pixels.
 * `qml::region::tests::a_thumbnail_is_a_hole_in_its_scene_while_it_is_shown`. */
extern "C" void solium_qml_scene_set_region_shown(SoliumQmlScene *scene, unsigned int id,
                                                  int shown, double x, double y, double width,
                                                  double height);

/* Say where in what the region's item pictures the picture it looks for is:
 * `count` squares, each x, y and side in its logical pixels, the most alike
 * first. `qml::region::tests::a_thumbnail_hears_where_its_picture_was_found`. */
extern "C" void solium_qml_scene_set_region_found(SoliumQmlScene *scene, unsigned int id,
                                                  const double *squares, int count);

class QRectF;
class SoliumAttached;
struct SoliumHosting;
class QQuickItem;

/* The regions of one scene's hosting, its items already polished: `names`
 * holds the text `out` points at. */
int solium_regions_read(SoliumHosting *hosting, QList<QByteArray> &names, SoliumQmlRegion *out,
                        int cap);
void solium_regions_drawn(SoliumHosting *hosting, unsigned int id, bool drawn);

void solium_regions_shown(SoliumHosting *hosting, unsigned int id, bool shown, const QRectF &place);
void solium_regions_found(SoliumHosting *hosting, unsigned int id, const double *squares,
                          int count);
/* An item's corners: its `Solium.radius`, or its own `radius`. Top-left
 * first and clockwise. */
void solium_region_radii(QQuickItem *item, double out[4]);

/* Read one region, whoever asks: where `item` is drawn in its scene. */
void solium_region_place(QQuickItem *item, SoliumQmlRegion *out);

#endif /* SOLIUM_QML_REGION_H */
