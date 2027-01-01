#include "data.h"

#include "host.h"

#include <QtCore/QByteArray>
#include <QtCore/QCoreApplication>
#include <QtCore/QHash>
#include <QtCore/QJsonDocument>
#include <QtCore/QJsonObject>
#include <QtCore/QJsonValue>
#include <QtCore/QList>
#include <QtCore/QPointer>
#include <QtCore/QVariant>
#include <QtQml/QJSEngine>
#include <QtQml/QQmlContext>
#include <QtQml/QQmlEngine>
#include <QtQml/QQmlPropertyMap>

/* A property of a context whose scenes read no published value. */
static const char REDACTED[] = "soliumDataRedacted";

/* The published values, one property a name, each with a change signal of its
 * own. A name nothing has published reads undefined, and a binding on it
 * hears it when something does. One per process, made on first use. */
static QQmlPropertyMap *published()
{
    static QQmlPropertyMap *map = [] {
        auto *made = new QQmlPropertyMap(QCoreApplication::instance());
        QQmlEngine::setObjectOwnership(made, QQmlEngine::CppOwnership);
        return made;
    }();
    return map;
}

static QQmlPropertyMap *nothing()
{
    static QQmlPropertyMap *map = [] {
        auto *made = new QQmlPropertyMap(QCoreApplication::instance());
        QQmlEngine::setObjectOwnership(made, QQmlEngine::CppOwnership);
        return made;
    }();
    return map;
}

bool solium_data_redacted(QObject *item)
{
    for (QQmlContext *context = qmlContext(item); context != nullptr;
         context = context->parentContext()) {
        if (context->property(REDACTED).toBool()) {
            return true;
        }
    }
    return false;
}

QObject *solium_data_of(QObject *item)
{
    return solium_data_redacted(item) ? nothing() : published();
}

void solium_data_redact(QQmlContext *context)
{
    context->setProperty(REDACTED, true);
}

/* JSON text as JavaScript has it: an object, an array, a number, a string. */
static QJSValue parsed(QJSEngine *engine, const char *json)
{
    if (engine == nullptr || json == nullptr) {
        return QJSValue(QJSValue::UndefinedValue);
    }
    const QJSValue parse =
        engine->globalObject().property(QStringLiteral("JSON")).property(QStringLiteral("parse"));
    const QJSValue value = parse.call({QString::fromUtf8(json)});
    return value.isError() ? QJSValue(QJSValue::UndefinedValue) : value;
}

extern "C" int solium_qml_data_set(const char *name, const char *json)
{
    QJSEngine *engine = solium_qml_js_engine();
    if (engine == nullptr || name == nullptr) {
        return 0;
    }
    const QString key = QString::fromUtf8(name);
    if (json == nullptr) {
        published()->insert(key, QVariant());
    } else {
        published()->insert(key, QVariant::fromValue(parsed(engine, json)));
    }
    return 1;
}

namespace {

struct Ask {
    unsigned long long id;
    QByteArray monitor;
    QByteArray action;
    QByteArray data;
};

struct Waiting {
    QPointer<QObject> by;
    QJSValue callback;
    /* Forgets the request with `by`, for as long as it waits. */
    QMetaObject::Connection gone;
};

QList<Ask> &asked()
{
    static QList<Ask> list;
    return list;
}

QHash<unsigned long long, Waiting> &waiting()
{
    static QHash<unsigned long long, Waiting> hash;
    return hash;
}

} // namespace

void solium_ask(QObject *by, const QString &monitor, const QString &action, const QJSValue &data,
                const QJSValue &callback)
{
    static unsigned long long last = 0;
    const unsigned long long id = ++last;
    /* Wrapped, as `Solium.send`'s data is: a bare value, or none at all, is
     * one document still. */
    const QJsonObject wrapped{
        {QStringLiteral("data"),
         QJsonValue::fromVariant(data.toVariant(QJSValue::ConvertJSObjects))}};
    if (callback.isCallable()) {
        // Its callback goes with the item, whether or not it is answered.
        const auto gone =
            QObject::connect(by, &QObject::destroyed, by, [id] { waiting().remove(id); });
        waiting().insert(id, {by, callback, gone});
    }
    asked().append({id, monitor.toUtf8(), action.toUtf8(),
                    QJsonDocument(wrapped).toJson(QJsonDocument::Compact)});
}

extern "C" int solium_qml_take_ask(unsigned long long *id, const char **monitor,
                                   const char **action, const char **data_json)
{
    if (asked().isEmpty()) {
        return 0;
    }
    static Ask taken;
    taken = asked().takeFirst();
    *id = taken.id;
    *monitor = taken.monitor.constData();
    *action = taken.action.constData();
    *data_json = taken.data.constData();
    return 1;
}

extern "C" void solium_qml_answer(unsigned long long id, const char *json, const char *error)
{
    const auto found = waiting().constFind(id);
    if (found == waiting().constEnd()) {
        return;
    }
    const Waiting wait = found.value();
    waiting().erase(found);
    QObject::disconnect(wait.gone);
    if (wait.by.isNull()) {
        return;
    }
    const QJSValue failed =
        error != nullptr ? QJSValue(QString::fromUtf8(error)) : QJSValue(QJSValue::UndefinedValue);
    const QJSValue result = wait.callback.call({parsed(solium_qml_js_engine(), json), failed});
    if (result.isError()) {
        qWarning("the callback of a Solium.request failed: %s",
                 qUtf8Printable(result.toString()));
    }
}
