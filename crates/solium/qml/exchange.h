#ifndef SOLIUM_QML_EXCHANGE_H
#define SOLIUM_QML_EXCHANGE_H

#include <stddef.h>

struct SoliumQmlScene;
class QQuickWindow;

/* What scenes and applications give each other: the text on the clipboard,
 * and what is dragged from one to the other (#369).
 *
 * Qt's own clipboard, which every field of a scene copies to and pastes from,
 * is a store in this process. The compositor keeps it and the session's the
 * same: what an application copied is put in it, and what a scene copied is
 * read from it and offered to applications.
 */

/* Start hearing what scenes copy. Once, after the application exists. */
void solium_exchange_start();

/* The window `scene` is drawn in, or none (host.cpp). */
QQuickWindow *solium_scene_window(const SoliumQmlScene *scene);

extern "C" {

/* The clipboard's text is this now, `len` bytes of UTF-8, or nothing for a
 * null. Not heard as a scene's copy. */
void solium_qml_clipboard_set(const char *text, size_t len);

/* What a scene copied since this was last asked, and 1; 0 when none did. The
 * text is UTF-8, and valid until the next call. */
int solium_qml_clipboard_take(const char **text, size_t *len);

/* Whether an item that takes drops, a DropArea, is at a point of a scene.
 * `qml::exchange::tests::a_drop_area_is_what_takes_a_drop`. */
int solium_qml_scene_takes_drop(const SoliumQmlScene *scene, double x, double y);

/* A drag over a scene: `kind` 0 as it comes and moves, 1 as it is let go, 2
 * as it leaves. `mimes` is its formats, one a line; `text` and `uris` are what
 * is known of it by now, or null. Returns whether the item there takes it.
 * `qml::exchange::tests::a_drop_area_hears_a_drag_and_its_files`. */
int solium_qml_scene_drag(SoliumQmlScene *scene, int kind, double x, double y, const char *mimes,
                          const char *text, size_t text_len, const char *uris, size_t uris_len,
                          unsigned buttons, unsigned modifiers);

/* Two fingers on a touchpad over a scene: `kind` 0 begins, 1 is `scale`, how
 * much larger than at the last, and `degrees` turned clockwise since, 2 ends.
 * `qml::exchange::tests::a_pinch_on_the_touchpad_reaches_a_pinch_handler`. */
void solium_qml_scene_pinch(SoliumQmlScene *scene, int kind, double x, double y, int fingers,
                            double scale, double degrees, unsigned long long time);

} /* extern "C" */

#endif
