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
    /* Whether the scene draws the picture itself, from a texture it is lent
     * (`solium_qml_scene_set_region_texture`), and the compositor does not: 1
     * while it has none, 2 once it has. */
    int picture_texture;
    /* The part of what it pictures that it shows, in that one's logical
     * pixels: x, y, width, height; all of it when it has no size. */
    double picture_part[4];
    /* The item's own size, before any transform. */
    double width, height;
    /* Its corners where it is drawn: top-left, top-right, bottom-right,
     * bottom-left, each x then y. */
    double corners[8];
    /* Its corner radii in its own pixels: top-left, top-right, bottom-right,
     * bottom-left. */
    double radii[4];
    /* Its `Solium.smoothing`, 0 to 1. */
    double smoothing;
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
 * order their items are painted in, when the scene changed since the last read;
 * return how many it has, which may be more than `cap`: ask again with room,
 * and `again` true, which reads whether or not anything changed. -1 when
 * nothing changed, for a scene with none that had none, and for one that is
 * not hosted or is not drawn.
 * `qml::region::tests::a_still_scene_is_not_asked_for_its_regions`,
 * `qml::region::tests::regions_are_read_in_the_order_their_items_are_painted`. */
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

/* Lend a region's item its picture as it is now: a buffer, by its plane, its
 * number (a buffer lent again has the same), and a fence to wait on before it
 * is read, or -1. The plane's descriptor is the caller's, the fence is taken.
 * `qml::region::tests::a_thumbnail_asked_for_as_a_texture_says_so`. */
struct SoliumLent
{
    unsigned long long number;
    int fd, stride;
    unsigned long long modifier;
    unsigned int fourcc;
    int width, height;
    int fence;
};
extern "C" void solium_qml_scene_set_region_texture(SoliumQmlScene *scene, unsigned int id,
                                                    const SoliumLent *lent);

class QRectF;
class SoliumAttached;
struct SoliumHosting;
class QQuickItem;

/* The regions of one scene's hosting, its items already polished: `names`
 * holds the text `out` points at. */
int solium_regions_read(SoliumHosting *hosting, QList<QByteArray> &names, SoliumQmlRegion *out,
                        int cap);
void solium_regions_drawn(SoliumHosting *hosting, unsigned int id, bool drawn);

void solium_regions_lent(SoliumHosting *hosting, unsigned int id, const SoliumLent &lent);
void solium_regions_shown(SoliumHosting *hosting, unsigned int id, int shown, const QRectF &place);
/* An item's corners: its `Solium.radius`, or its own `radius`. Top-left
 * first and clockwise. */
void solium_region_radii(QQuickItem *item, double out[4]);
/* How far they ease into its sides: its `Solium.smoothing`. */
double solium_region_smoothing(QQuickItem *item);

/* Read one region, whoever asks: where `item` is drawn in its scene. */
void solium_region_place(QQuickItem *item, SoliumQmlRegion *out);

#endif /* SOLIUM_QML_REGION_H */
