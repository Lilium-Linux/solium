/*
 * The machine's services for scenes (#167): see system.h.
 */
#include "system.h"

#include <array>

#include <QtCore/QCoreApplication>
#include <QtCore/QJsonDocument>
#include <QtQml/QQmlContext>
#include <QtQml/QQmlEngine>
#include <QtQml/qqml.h>

#include "host.h"
#include "notifications.h"

namespace {

constexpr int SERVICES = 7;

/* The services something has read, as bits. */
int wanted = 0;

/* What of a service the lock may show: nothing with a name in it. */
bool shown_at_the_lock(SoliumService service, const QString &name)
{
    static const QStringList network{
        QStringLiteral("available"), QStringLiteral("state"),   QStringLiteral("online"),
        QStringLiteral("kind"),      QStringLiteral("signal"),  QStringLiteral("hasWifi"),
        QStringLiteral("wifi"),      QStringLiteral("wired"),   QStringLiteral("airplane"),
        QStringLiteral("connectivity")};
    static const QStringList bluetooth{QStringLiteral("available"), QStringLiteral("powered"),
                                       QStringLiteral("connected")};
    switch (service) {
    case SoliumService::Network:
        return network.contains(name);
    case SoliumService::Bluetooth:
        return bluetooth.contains(name);
    default:
        return true;
    }
}

template <typename Row> SoliumRow *make_row(QObject *parent)
{
    return new Row(parent);
}

template <typename Row> SoliumRows *make_rows()
{
    return new SoliumRows(&Row::staticMetaObject, make_row<Row>, SoliumRows::Retire::AfterGrace,
                          "id");
}

} // namespace

SoliumServiceState::SoliumServiceState(SoliumService service, bool redacted)
    : m_service(service), m_redacted(redacted)
{
}

QVariant SoliumServiceState::value(const char *name) const
{
    wanted |= 1 << static_cast<int>(m_service);
    return m_state.value(QString::fromLatin1(name));
}

void SoliumServiceState::setState(const QVariantMap &state)
{
    QVariantMap next = state;
    if (m_redacted) {
        for (auto each = next.begin(); each != next.end();) {
            each = shown_at_the_lock(m_service, each.key()) ? std::next(each) : next.erase(each);
        }
    }
    if (next == m_state) {
        return;
    }
    const QVariant before = m_state.value(QStringLiteral("asking"));
    const QVariant now = next.value(QStringLiteral("asking"));
    m_state = next;
    emit stateChanged();
    if (!now.isNull() && now != before) {
        emit asked();
    }
}

QObject *SoliumServiceState::list(int model) const
{
    wanted |= 1 << static_cast<int>(m_service);
    return m_redacted ? solium_rows_redacted(model) : solium_rows(model);
}

void SoliumServiceState::call(const char *action, const QJsonObject &data) const
{
    solium_service_call(QString::fromLatin1(action), data);
}

void SoliumServiceRow::call(const char *action, QJsonObject data) const
{
    // A row that left is nobody to call.
    if (!present) {
        return;
    }
    data.insert(QStringLiteral("id"), id());
    solium_service_call(QString::fromLatin1(action), data);
}

QObject *SoliumNetwork::devices() const
{
    return list(SOLIUM_QML_ROWS_NETWORK_DEVICES);
}

QObject *SoliumNetwork::accessPoints() const
{
    return list(SOLIUM_QML_ROWS_ACCESS_POINTS);
}

QObject *SoliumNetwork::vpns() const
{
    return list(SOLIUM_QML_ROWS_VPNS);
}

void SoliumNetwork::connect(const QString &id)
{
    call("network.connect", QJsonObject{{QStringLiteral("id"), id}});
}

void SoliumNetwork::connectHidden(const QString &ssid, bool secured)
{
    call("network.connect", QJsonObject{{QStringLiteral("ssid"), ssid},
                                        {QStringLiteral("secured"), secured}});
}

void SoliumNetwork::disconnect(const QString &id)
{
    call("network.disconnect",
         id.isEmpty() ? QJsonObject() : QJsonObject{{QStringLiteral("id"), id}});
}

void SoliumNetwork::forget(const QString &id)
{
    call("network.forget", QJsonObject{{QStringLiteral("id"), id}});
}

void SoliumNetwork::setWifi(bool on)
{
    call("network.wifi", QJsonObject{{QStringLiteral("value"), on}});
}

void SoliumNetwork::setAirplane(bool on)
{
    call("network.airplane", QJsonObject{{QStringLiteral("value"), on}});
}

void SoliumNetwork::setVpn(const QString &id, bool on)
{
    call("network.vpn",
         QJsonObject{{QStringLiteral("id"), id}, {QStringLiteral("value"), on}});
}

QObject *SoliumBluetooth::devices() const
{
    return list(SOLIUM_QML_ROWS_BLUETOOTH_DEVICES);
}

void SoliumBluetooth::setPowered(bool on)
{
    call("bluetooth.power", QJsonObject{{QStringLiteral("value"), on}});
}

void SoliumBluetooth::setDiscovering(bool on)
{
    call("bluetooth.discover", QJsonObject{{QStringLiteral("value"), on}});
}

void SoliumBluetooth::setDiscoverable(bool on)
{
    call("bluetooth.discoverable", QJsonObject{{QStringLiteral("value"), on}});
}

void SoliumBluetooth::answer(const QVariant &answer)
{
    const bool flag = answer.typeId() == QMetaType::Bool;
    call("bluetooth.answer",
         QJsonObject{{QStringLiteral("value"),
                      flag ? QJsonValue(answer.toBool()) : QJsonValue(answer.toString())}});
}

QObject *SoliumPower::batteries() const
{
    return list(SOLIUM_QML_ROWS_BATTERIES);
}

void SoliumPower::setProfile(const QString &profile)
{
    call("power.profile", QJsonObject{{QStringLiteral("value"), profile}});
}

QObject *SoliumBrightness::panels() const
{
    return list(SOLIUM_QML_ROWS_PANELS);
}

void SoliumBrightness::set(double level)
{
    call("brightness.set", QJsonObject{{QStringLiteral("value"), level}});
}

void SoliumBrightness::adjust(double by)
{
    call("brightness.set", QJsonObject{{QStringLiteral("by"), by}});
}

QObject *SoliumSession::inhibitors() const
{
    return list(SOLIUM_QML_ROWS_INHIBITORS);
}

void SoliumNightLight::setOn(bool on)
{
    call("night_light.set", QJsonObject{{QStringLiteral("on"), on}});
}

void SoliumNightLight::followSchedule()
{
    call("night_light.set", QJsonObject{{QStringLiteral("on"), QStringLiteral("auto")}});
}

void SoliumNightLight::setTemperature(double kelvins)
{
    call("night_light.set", QJsonObject{{QStringLiteral("temperature"), kelvins}});
}

SoliumServiceState *solium_service(SoliumService service, bool redacted)
{
    static std::array<SoliumServiceState *, SERVICES * 2> held{};
    SoliumServiceState *&one =
        held.at(static_cast<std::size_t>(service) * 2 + (redacted ? 1 : 0));
    if (one == nullptr) {
        switch (service) {
        case SoliumService::Network:
            one = new SoliumNetwork(redacted);
            break;
        case SoliumService::Bluetooth:
            one = new SoliumBluetooth(redacted);
            break;
        case SoliumService::Power:
            one = new SoliumPower(redacted);
            break;
        case SoliumService::Brightness:
            one = new SoliumBrightness(redacted);
            break;
        case SoliumService::Session:
            one = new SoliumSession(redacted);
            break;
        case SoliumService::NightLight:
            one = new SoliumNightLight(redacted);
            break;
        case SoliumService::Sensors:
            one = new SoliumSensors(redacted);
            break;
        }
        QQmlEngine::setObjectOwnership(one, QQmlEngine::CppOwnership);
    }
    return one;
}

void solium_register_services()
{
    qmlRegisterAnonymousType<SoliumNetwork>(SOLIUM_NATIVE_URI, 1);
    qmlRegisterAnonymousType<SoliumBluetooth>(SOLIUM_NATIVE_URI, 1);
    qmlRegisterAnonymousType<SoliumPower>(SOLIUM_NATIVE_URI, 1);
    qmlRegisterAnonymousType<SoliumBrightness>(SOLIUM_NATIVE_URI, 1);
    qmlRegisterAnonymousType<SoliumSession>(SOLIUM_NATIVE_URI, 1);
    qmlRegisterAnonymousType<SoliumNightLight>(SOLIUM_NATIVE_URI, 1);
    qmlRegisterAnonymousType<SoliumSensors>(SOLIUM_NATIVE_URI, 1);
    qmlRegisterAnonymousType<SoliumNetworkDevice>(SOLIUM_NATIVE_URI, 1);
    qmlRegisterAnonymousType<SoliumAccessPoint>(SOLIUM_NATIVE_URI, 1);
    qmlRegisterAnonymousType<SoliumVpn>(SOLIUM_NATIVE_URI, 1);
    qmlRegisterAnonymousType<SoliumBluetoothDevice>(SOLIUM_NATIVE_URI, 1);
    qmlRegisterAnonymousType<SoliumBattery>(SOLIUM_NATIVE_URI, 1);
    qmlRegisterAnonymousType<SoliumPanel>(SOLIUM_NATIVE_URI, 1);
    qmlRegisterAnonymousType<SoliumInhibitor>(SOLIUM_NATIVE_URI, 1);
}

void solium_name_services(QQmlContext *context, bool redacted)
{
    const std::array<std::pair<const char *, SoliumService>, SERVICES> names{{
        {"Network", SoliumService::Network},
        {"Bluetooth", SoliumService::Bluetooth},
        {"Power", SoliumService::Power},
        {"Brightness", SoliumService::Brightness},
        {"Session", SoliumService::Session},
        {"NightLight", SoliumService::NightLight},
        {"Sensors", SoliumService::Sensors},
    }};
    for (const auto &[name, service] : names) {
        context->setContextProperty(QString::fromLatin1(name), solium_service(service, redacted));
    }
}

SoliumRows *solium_make_service_rows(int model)
{
    switch (model) {
    case SOLIUM_QML_ROWS_NETWORK_DEVICES:
        return make_rows<SoliumNetworkDevice>();
    case SOLIUM_QML_ROWS_ACCESS_POINTS:
        return make_rows<SoliumAccessPoint>();
    case SOLIUM_QML_ROWS_VPNS:
        return make_rows<SoliumVpn>();
    case SOLIUM_QML_ROWS_BLUETOOTH_DEVICES:
        return make_rows<SoliumBluetoothDevice>();
    case SOLIUM_QML_ROWS_BATTERIES:
        return make_rows<SoliumBattery>();
    case SOLIUM_QML_ROWS_PANELS:
        return make_rows<SoliumPanel>();
    case SOLIUM_QML_ROWS_INHIBITORS:
        return make_rows<SoliumInhibitor>();
    default:
        return nullptr;
    }
}

/* A service's own values, as a JSON object. 0 before Qt has started, so they
 * are sent again. */
extern "C" int solium_qml_set_service(int service, const char *json)
{
    if (QCoreApplication::instance() == nullptr || json == nullptr || service < 0
        || service >= SERVICES) {
        return 0;
    }
    const QVariantMap state =
        QJsonDocument::fromJson(QByteArray(json)).object().toVariantMap();
    for (const bool redacted : {false, true}) {
        solium_service(static_cast<SoliumService>(service), redacted)->setState(state);
    }
    return 1;
}

/* An action the service refused, told to the scenes of the session. */
extern "C" void solium_qml_service_failed(int service, const char *action, const char *error)
{
    if (QCoreApplication::instance() == nullptr || service < 0 || service >= SERVICES) {
        return;
    }
    emit solium_service(static_cast<SoliumService>(service), false)
        ->failed(QString::fromUtf8(action), QString::fromUtf8(error));
}

/* The services a scene has read, as bits. */
extern "C" int solium_qml_system_wanted()
{
    return wanted;
}
