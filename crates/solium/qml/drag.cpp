#include "drag.h"

#include <QtCore/QCoreApplication>
#include <QtCore/QJsonArray>
#include <QtCore/QJsonDocument>
#include <QtCore/QJsonObject>
#include <QtCore/QJsonParseError>
#include <QtQml/QQmlEngine>

void SoliumDrag::publish(const QJsonObject &next)
{
    const QString state = next.value(QStringLiteral("state")).toString(m_state);
    const QString action = next.value(QStringLiteral("action")).toString(m_action);
    QStringList mime_types;
    for (const QJsonValue &each : next.value(QStringLiteral("mimeTypes")).toArray()) {
        mime_types.append(each.toString());
    }
    const bool icon = next.value(QStringLiteral("icon")).toBool(m_icon);
    const double width = next.value(QStringLiteral("width")).toDouble(m_width);
    const double height = next.value(QStringLiteral("height")).toDouble(m_height);
    const double margin = next.value(QStringLiteral("margin")).toDouble(m_margin);
    const QJsonObject moving = next.value(QStringLiteral("velocity")).toObject();
    const QPointF velocity(moving.value(QStringLiteral("x")).toDouble(m_velocity.x()),
                           moving.value(QStringLiteral("y")).toDouble(m_velocity.y()));
    const double progress = next.value(QStringLiteral("progress")).toDouble(m_progress);

    const bool state_moved = state != m_state;
    const bool action_moved = action != m_action;
    const bool mime_types_moved = mime_types != m_mime_types;
    const bool icon_moved = icon != m_icon;
    const bool width_moved = width != m_width;
    const bool height_moved = height != m_height;
    const bool margin_moved = margin != m_margin;
    const bool velocity_moved = velocity != m_velocity;
    const bool progress_moved = progress != m_progress;
    m_state = state;
    m_action = action;
    m_mime_types = mime_types;
    m_icon = icon;
    m_width = width;
    m_height = height;
    m_margin = margin;
    m_velocity = velocity;
    m_progress = progress;

    if (state_moved) {
        emit stateChanged();
    }
    if (action_moved) {
        emit actionChanged();
    }
    if (mime_types_moved) {
        emit mimeTypesChanged();
    }
    if (icon_moved) {
        emit iconChanged();
    }
    if (width_moved) {
        emit widthChanged();
    }
    if (height_moved) {
        emit heightChanged();
    }
    if (margin_moved) {
        emit marginChanged();
    }
    if (velocity_moved) {
        emit velocityChanged();
    }
    if (progress_moved) {
        emit progressChanged();
    }
}

SoliumDrag *solium_drag()
{
    static SoliumDrag *instance = nullptr;
    if (instance == nullptr) {
        instance = new SoliumDrag();
        QQmlEngine::setObjectOwnership(instance, QQmlEngine::CppOwnership);
    }
    return instance;
}

/* What `models::drag::publish` hands over when the drag changed: the values,
 * as one JSON object. 0 when Qt has not started, so the compositor sends it
 * again. `qml::drag::tests::a_published_drag_reaches_solium_drag`. */
extern "C" int solium_qml_drag_publish(const char *json)
{
    if (QCoreApplication::instance() == nullptr || json == nullptr) {
        return 0;
    }
    QJsonParseError parsed{};
    const QJsonDocument document = QJsonDocument::fromJson(QByteArray(json), &parsed);
    if (parsed.error != QJsonParseError::NoError || !document.isObject()) {
        return 0;
    }
    solium_drag()->publish(document.object());
    return 1;
}
