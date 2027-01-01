#ifndef SOLIUM_QML_DATA_H
#define SOLIUM_QML_DATA_H

#include <QtCore/QObject>
#include <QtCore/QString>
#include <QtQml/QJSValue>

class QQmlContext;

/* What the configuration tells every scene and answers it (#474): the values
 * `sol.publish` set, which every scene reads as `Solium.data.<name>`, and the
 * requests scenes make with `Solium.request`.
 */

/* The object `Solium.data` is for `item`: the session's, or for a scene drawn
 * over the lock one with nothing in it.
 * `qml::data::tests::a_lock_scene_reads_no_published_value`. */
QObject *solium_data_of(QObject *item);

/* Whether `item` is in a scene drawn over the lock. */
bool solium_data_redacted(QObject *item);

/* Say that what `context` holds is drawn over the lock. */
void solium_data_redact(QQmlContext *context);

/* Queue `action` with `data` for the configuration, and call `callback` with
 * its answer and what went wrong; `by` is whose callback it is, and one that
 * is gone by then hears nothing.
 * `qml::data::tests::a_request_is_queued_and_its_callback_hears_the_answer`. */
void solium_ask(QObject *by, const QString &monitor, const QString &action, const QJSValue &data,
                const QJSValue &callback);

extern "C" {

/* `Solium.data.<name>` is this JSON now, or undefined for null. Only a scene
 * that reads the name hears it. Returns whether Qt took it. */
int solium_qml_data_set(const char *name, const char *json);

/* The oldest request no one has been handed, and 1; 0 when there is none.
 * The strings are valid until the next call. */
int solium_qml_take_ask(unsigned long long *id, const char **monitor, const char **action,
                        const char **data_json);

/* Answer request `id` with a value as JSON, null for nothing, or with what
 * went wrong. An id that was answered before is ignored. */
void solium_qml_answer(unsigned long long id, const char *json, const char *error);

} /* extern "C" */

#endif
