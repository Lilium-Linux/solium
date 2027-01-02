/*
 * The machine's services for scenes (#167): `Network`, `Bluetooth`, `Power`,
 * `Brightness`, `Session`, `NightLight` and
 * `Sensors`.
 *
 * Each is its own values, sent by Rust whole when one of them changed, and
 * lists of rows, which are keyed row models like every other. Nothing here
 * decides anything, and the calls a scene makes are queued for Rust: the
 * direct path, as `Media`'s are.
 *
 * **Reading one is what starts it.** Rust follows a service only once a
 * property of it has been read (`solium_qml_system_wanted`), so a shell that
 * shows no Bluetooth never has a connection to it; until the service has
 * answered, `available` is false
 * (`qml::hosted::tests::a_service_is_wanted_once_a_scene_reads_it`).
 *
 * The lock's scenes read each of them without what is the user's own: no
 * network's or device's name, no list but the panels, and nothing that asks
 * (`lock_auth::tests::a_lock_scene_reads_no_network_no_device_and_no_inhibitor`).
 */
#ifndef SOLIUM_QML_SYSTEM_H
#define SOLIUM_QML_SYSTEM_H

#include "rows.h"

#include <QtCore/QJsonObject>
#include <QtCore/QObject>
#include <QtCore/QStringList>
#include <QtCore/QVariant>

/* The services, by their numbers in `services::system::Which`. */
enum class SoliumService { Network, Bluetooth, Power, Brightness, Session, NightLight, Sensors };

/* One service's own values. */
class SoliumServiceState : public QObject
{
    Q_OBJECT
    Q_PROPERTY(bool available READ available NOTIFY stateChanged)
public:
    SoliumServiceState(SoliumService service, bool redacted);
    bool available() const { return value("available").toBool(); }
    void setState(const QVariantMap &state);

signals:
    void stateChanged();
    /* The service asks the user something: `asking` says what. */
    void asked();
    /* An action was sent and the service refused it. */
    void failed(const QString &action, const QString &error);

protected:
    /* A value, and with it the word that somebody reads this service. */
    QVariant value(const char *name) const;
    QObject *list(int model) const;
    void call(const char *action, const QJsonObject &data = {}) const;

private:
    SoliumService m_service;
    bool m_redacted;
    QVariantMap m_state;
};

/* A row of one of their lists. One that left reads `present: false` for a
 * short grace, as everywhere. Text in them is the outside's own: show it with
 * `textFormat: Text.PlainText`. */
class SoliumServiceRow : public SoliumRow
{
    Q_OBJECT
    Q_PROPERTY(bool present READ isPresent NOTIFY changed)
    Q_PROPERTY(bool valid READ isPresent NOTIFY changed)
    Q_PROPERTY(QString id READ id NOTIFY changed)
public:
    using SoliumRow::SoliumRow;
    bool isPresent() const { return present; }
    QString id() const { return value("id").toString(); }
    void announce() override { emit changed(); }
signals:
    void changed();

protected:
    void call(const char *action, QJsonObject data = {}) const;
};

class SoliumNetworkDevice : public SoliumServiceRow
{
    Q_OBJECT
    Q_PROPERTY(QString kind READ kind NOTIFY changed)
    Q_PROPERTY(QString state READ state NOTIFY changed)
    Q_PROPERTY(QString connection READ connection NOTIFY changed)
    Q_PROPERTY(QString address READ address NOTIFY changed)
    Q_PROPERTY(bool carrier READ carrier NOTIFY changed)
public:
    using SoliumServiceRow::SoliumServiceRow;
    QString kind() const { return value("kind").toString(); }
    QString state() const { return value("state").toString(); }
    QString connection() const { return value("connection").toString(); }
    QString address() const { return value("address").toString(); }
    bool carrier() const { return value("carrier").toBool(); }
    Q_INVOKABLE void disconnect() { call("network.disconnect"); }
};

class SoliumAccessPoint : public SoliumServiceRow
{
    Q_OBJECT
    Q_PROPERTY(QString ssid READ ssid NOTIFY changed)
    Q_PROPERTY(double signal READ strength NOTIFY changed)
    Q_PROPERTY(QString security READ security NOTIFY changed)
    Q_PROPERTY(bool secured READ secured NOTIFY changed)
    Q_PROPERTY(QString band READ band NOTIFY changed)
    Q_PROPERTY(bool saved READ saved NOTIFY changed)
    Q_PROPERTY(bool active READ active NOTIFY changed)
    Q_PROPERTY(bool connecting READ connecting NOTIFY changed)
public:
    using SoliumServiceRow::SoliumServiceRow;
    QString ssid() const { return value("ssid").toString(); }
    double strength() const { return value("signal").toDouble(); }
    QString security() const { return value("security").toString(); }
    bool secured() const { return value("secured").toBool(); }
    QString band() const { return value("band").toString(); }
    bool saved() const { return value("saved").toBool(); }
    bool active() const { return value("active").toBool(); }
    bool connecting() const { return value("connecting").toBool(); }
    Q_INVOKABLE void connect() { call("network.connect"); }
    Q_INVOKABLE void forget() { call("network.forget"); }
};

class SoliumVpn : public SoliumServiceRow
{
    Q_OBJECT
    Q_PROPERTY(QString name READ name NOTIFY changed)
    Q_PROPERTY(QString kind READ kind NOTIFY changed)
    Q_PROPERTY(bool active READ active NOTIFY changed)
    Q_PROPERTY(bool connecting READ connecting NOTIFY changed)
public:
    using SoliumServiceRow::SoliumServiceRow;
    QString name() const { return value("name").toString(); }
    QString kind() const { return value("kind").toString(); }
    bool active() const { return value("active").toBool(); }
    bool connecting() const { return value("connecting").toBool(); }
    Q_INVOKABLE void setActive(bool on)
    {
        call("network.vpn", QJsonObject{{QStringLiteral("value"), on}});
    }
};

class SoliumBluetoothDevice : public SoliumServiceRow
{
    Q_OBJECT
    Q_PROPERTY(QString name READ name NOTIFY changed)
    Q_PROPERTY(QString icon READ icon NOTIFY changed)
    Q_PROPERTY(bool paired READ paired NOTIFY changed)
    Q_PROPERTY(bool trusted READ trusted NOTIFY changed)
    Q_PROPERTY(bool connected READ connected NOTIFY changed)
    Q_PROPERTY(bool near READ near NOTIFY changed)
    Q_PROPERTY(QString busy READ busy NOTIFY changed)
    Q_PROPERTY(QVariant battery READ battery NOTIFY changed)
public:
    using SoliumServiceRow::SoliumServiceRow;
    QString name() const { return value("name").toString(); }
    QString icon() const { return value("icon").toString(); }
    bool paired() const { return value("paired").toBool(); }
    bool trusted() const { return value("trusted").toBool(); }
    bool connected() const { return value("connected").toBool(); }
    bool near() const { return value("near").toBool(); }
    QString busy() const { return value("busy").toString(); }
    QVariant battery() const { return value("battery"); }
    Q_INVOKABLE void connect() { call("bluetooth.connect"); }
    Q_INVOKABLE void disconnect() { call("bluetooth.disconnect"); }
    Q_INVOKABLE void pair() { call("bluetooth.pair"); }
    Q_INVOKABLE void remove() { call("bluetooth.remove"); }
    Q_INVOKABLE void setTrusted(bool on)
    {
        call("bluetooth.trust", QJsonObject{{QStringLiteral("value"), on}});
    }
};

class SoliumBattery : public SoliumServiceRow
{
    Q_OBJECT
    Q_PROPERTY(QString kind READ kind NOTIFY changed)
    Q_PROPERTY(QString name READ name NOTIFY changed)
    Q_PROPERTY(bool machine READ machine NOTIFY changed)
    Q_PROPERTY(double level READ level NOTIFY changed)
    Q_PROPERTY(bool coarse READ coarse NOTIFY changed)
    Q_PROPERTY(QString state READ state NOTIFY changed)
    Q_PROPERTY(bool charging READ charging NOTIFY changed)
    Q_PROPERTY(QVariant timeToFull READ timeToFull NOTIFY changed)
    Q_PROPERTY(QVariant timeToEmpty READ timeToEmpty NOTIFY changed)
public:
    using SoliumServiceRow::SoliumServiceRow;
    QString kind() const { return value("kind").toString(); }
    QString name() const { return value("name").toString(); }
    bool machine() const { return value("machine").toBool(); }
    double level() const { return value("level").toDouble(); }
    bool coarse() const { return value("coarse").toBool(); }
    QString state() const { return value("state").toString(); }
    bool charging() const { return value("charging").toBool(); }
    QVariant timeToFull() const { return value("timeToFull"); }
    QVariant timeToEmpty() const { return value("timeToEmpty"); }
};

class SoliumPanel : public SoliumServiceRow
{
    Q_OBJECT
    Q_PROPERTY(double level READ level NOTIFY changed)
    Q_PROPERTY(int steps READ steps NOTIFY changed)
public:
    using SoliumServiceRow::SoliumServiceRow;
    double level() const { return value("level").toDouble(); }
    int steps() const { return value("steps").toInt(); }
    Q_INVOKABLE void set(double level)
    {
        call("brightness.set", QJsonObject{{QStringLiteral("value"), level}});
    }
};

class SoliumInhibitor : public SoliumServiceRow
{
    Q_OBJECT
    Q_PROPERTY(QString who READ who NOTIFY changed)
    Q_PROPERTY(QString why READ why NOTIFY changed)
    Q_PROPERTY(QStringList what READ what NOTIFY changed)
    Q_PROPERTY(bool blocks READ blocks NOTIFY changed)
    Q_PROPERTY(int pid READ pid NOTIFY changed)
public:
    using SoliumServiceRow::SoliumServiceRow;
    QString who() const { return value("who").toString(); }
    QString why() const { return value("why").toString(); }
    QStringList what() const { return value("what").toStringList(); }
    bool blocks() const { return value("blocks").toBool(); }
    int pid() const { return value("pid").toInt(); }
};

class SoliumNetwork : public SoliumServiceState
{
    Q_OBJECT
    Q_PROPERTY(QString state READ state NOTIFY stateChanged)
    Q_PROPERTY(bool online READ online NOTIFY stateChanged)
    Q_PROPERTY(QString connectivity READ connectivity NOTIFY stateChanged)
    Q_PROPERTY(QString kind READ kind NOTIFY stateChanged)
    Q_PROPERTY(QString name READ name NOTIFY stateChanged)
    Q_PROPERTY(double signal READ strength NOTIFY stateChanged)
    Q_PROPERTY(bool hasWifi READ hasWifi NOTIFY stateChanged)
    Q_PROPERTY(bool wifi READ wifi NOTIFY stateChanged)
    Q_PROPERTY(bool wifiBlocked READ wifiBlocked NOTIFY stateChanged)
    Q_PROPERTY(bool wired READ wired NOTIFY stateChanged)
    Q_PROPERTY(bool airplane READ airplane NOTIFY stateChanged)
    Q_PROPERTY(bool scanning READ scanning NOTIFY stateChanged)
    /* `{ id, ssid, security, wrong }` while a network wants its password,
     * else null. What is typed for it goes into a `SecretField`. */
    Q_PROPERTY(QVariant asking READ asking NOTIFY stateChanged)
    Q_PROPERTY(QObject *devices READ devices CONSTANT)
    Q_PROPERTY(QObject *accessPoints READ accessPoints CONSTANT)
    Q_PROPERTY(QObject *vpns READ vpns CONSTANT)
public:
    explicit SoliumNetwork(bool redacted) : SoliumServiceState(SoliumService::Network, redacted) {}
    QString state() const { return value("state").toString(); }
    bool online() const { return value("online").toBool(); }
    QString connectivity() const { return value("connectivity").toString(); }
    QString kind() const { return value("kind").toString(); }
    QString name() const { return value("name").toString(); }
    double strength() const { return value("signal").toDouble(); }
    bool hasWifi() const { return value("hasWifi").toBool(); }
    bool wifi() const { return value("wifi").toBool(); }
    bool wifiBlocked() const { return value("wifiBlocked").toBool(); }
    bool wired() const { return value("wired").toBool(); }
    bool airplane() const { return value("airplane").toBool(); }
    bool scanning() const { return value("scanning").toBool(); }
    QVariant asking() const { return value("asking"); }
    QObject *devices() const;
    QObject *accessPoints() const;
    QObject *vpns() const;
    Q_INVOKABLE void scan() { call("network.scan"); }
    Q_INVOKABLE void connect(const QString &id);
    /* A network that hides its name. */
    Q_INVOKABLE void connectHidden(const QString &ssid, bool secured = true);
    /* The password typed into the `SecretField`, sent; Return does it too. */
    Q_INVOKABLE void answer() { call("network.answer"); }
    Q_INVOKABLE void cancel() { call("network.cancel"); }
    /* The Wi-Fi, or the device with this name. */
    Q_INVOKABLE void disconnect(const QString &id = QString());
    Q_INVOKABLE void forget(const QString &id);
    Q_INVOKABLE void setWifi(bool on);
    Q_INVOKABLE void setAirplane(bool on);
    Q_INVOKABLE void setVpn(const QString &id, bool on);
};

class SoliumBluetooth : public SoliumServiceState
{
    Q_OBJECT
    Q_PROPERTY(QString name READ name NOTIFY stateChanged)
    Q_PROPERTY(bool powered READ powered NOTIFY stateChanged)
    Q_PROPERTY(bool discovering READ discovering NOTIFY stateChanged)
    Q_PROPERTY(bool discoverable READ discoverable NOTIFY stateChanged)
    Q_PROPERTY(int connected READ connected NOTIFY stateChanged)
    /* `{ id, name, question, code }` while a pairing asks, else null. */
    Q_PROPERTY(QVariant asking READ asking NOTIFY stateChanged)
    Q_PROPERTY(QObject *devices READ devices CONSTANT)
public:
    explicit SoliumBluetooth(bool redacted)
        : SoliumServiceState(SoliumService::Bluetooth, redacted)
    {
    }
    QString name() const { return value("name").toString(); }
    bool powered() const { return value("powered").toBool(); }
    bool discovering() const { return value("discovering").toBool(); }
    bool discoverable() const { return value("discoverable").toBool(); }
    int connected() const { return value("connected").toInt(); }
    QVariant asking() const { return value("asking"); }
    QObject *devices() const;
    Q_INVOKABLE void setPowered(bool on);
    Q_INVOKABLE void setDiscovering(bool on);
    Q_INVOKABLE void setDiscoverable(bool on);
    /* A pairing's question answered: true or false, or the code. */
    Q_INVOKABLE void answer(const QVariant &answer);
    Q_INVOKABLE void cancel() { call("bluetooth.cancel"); }
};

class SoliumPower : public SoliumServiceState
{
    Q_OBJECT
    Q_PROPERTY(bool onBattery READ onBattery NOTIFY stateChanged)
    Q_PROPERTY(bool hasBattery READ hasBattery NOTIFY stateChanged)
    Q_PROPERTY(double level READ level NOTIFY stateChanged)
    Q_PROPERTY(QString state READ state NOTIFY stateChanged)
    Q_PROPERTY(bool charging READ charging NOTIFY stateChanged)
    Q_PROPERTY(QVariant timeToFull READ timeToFull NOTIFY stateChanged)
    Q_PROPERTY(QVariant timeToEmpty READ timeToEmpty NOTIFY stateChanged)
    Q_PROPERTY(bool hasLid READ hasLid NOTIFY stateChanged)
    Q_PROPERTY(bool lidClosed READ lidClosed NOTIFY stateChanged)
    Q_PROPERTY(QString profile READ profile NOTIFY stateChanged)
    Q_PROPERTY(QStringList profiles READ profiles NOTIFY stateChanged)
    Q_PROPERTY(QString degraded READ degraded NOTIFY stateChanged)
    Q_PROPERTY(QObject *batteries READ batteries CONSTANT)
public:
    explicit SoliumPower(bool redacted) : SoliumServiceState(SoliumService::Power, redacted) {}
    bool onBattery() const { return value("onBattery").toBool(); }
    bool hasBattery() const { return value("hasBattery").toBool(); }
    double level() const { return value("level").toDouble(); }
    QString state() const { return value("state").toString(); }
    bool charging() const { return value("charging").toBool(); }
    QVariant timeToFull() const { return value("timeToFull"); }
    QVariant timeToEmpty() const { return value("timeToEmpty"); }
    bool hasLid() const { return value("hasLid").toBool(); }
    bool lidClosed() const { return value("lidClosed").toBool(); }
    QString profile() const { return value("profile").toString(); }
    QStringList profiles() const { return value("profiles").toStringList(); }
    QString degraded() const { return value("degraded").toString(); }
    QObject *batteries() const;
    Q_INVOKABLE void setProfile(const QString &profile);
};

class SoliumBrightness : public SoliumServiceState
{
    Q_OBJECT
    Q_PROPERTY(double level READ level NOTIFY stateChanged)
    Q_PROPERTY(QObject *panels READ panels CONSTANT)
public:
    explicit SoliumBrightness(bool redacted)
        : SoliumServiceState(SoliumService::Brightness, redacted)
    {
    }
    double level() const { return value("level").toDouble(); }
    QObject *panels() const;
    /* As often as a frame: the newest level asked for is what is set. */
    Q_INVOKABLE void set(double level);
    Q_INVOKABLE void adjust(double by);
};

class SoliumSession : public SoliumServiceState
{
    Q_OBJECT
    Q_PROPERTY(bool canSuspend READ canSuspend NOTIFY stateChanged)
    Q_PROPERTY(bool canHibernate READ canHibernate NOTIFY stateChanged)
    Q_PROPERTY(bool canRestart READ canRestart NOTIFY stateChanged)
    Q_PROPERTY(bool canPowerOff READ canPowerOff NOTIFY stateChanged)
    Q_PROPERTY(bool canLogOut READ canLogOut CONSTANT)
    Q_PROPERTY(QObject *inhibitors READ inhibitors CONSTANT)
public:
    explicit SoliumSession(bool redacted)
        : SoliumServiceState(SoliumService::Session, redacted), m_locked(redacted)
    {
    }
    bool canSuspend() const { return value("canSuspend").toBool(); }
    bool canHibernate() const { return value("canHibernate").toBool(); }
    bool canRestart() const { return value("canRestart").toBool(); }
    bool canPowerOff() const { return value("canPowerOff").toBool(); }
    bool canLogOut() const { return !m_locked; }
    QObject *inhibitors() const;
    Q_INVOKABLE void suspend() { call("session.suspend"); }
    Q_INVOKABLE void hibernate() { call("session.hibernate"); }
    Q_INVOKABLE void restart() { call("session.restart"); }
    Q_INVOKABLE void powerOff() { call("session.power_off"); }
    Q_INVOKABLE void logOut() { call("session.log_out"); }

private:
    bool m_locked;
};

class SoliumNightLight : public SoliumServiceState
{
    Q_OBJECT
    Q_PROPERTY(bool on READ isOn NOTIFY stateChanged)
    Q_PROPERTY(bool byHand READ byHand NOTIFY stateChanged)
    Q_PROPERTY(bool scheduled READ scheduled NOTIFY stateChanged)
    Q_PROPERTY(double temperature READ temperature NOTIFY stateChanged)
    Q_PROPERTY(double day READ day NOTIFY stateChanged)
    Q_PROPERTY(double now READ now NOTIFY stateChanged)
    Q_PROPERTY(QString from READ from NOTIFY stateChanged)
    Q_PROPERTY(QString to READ to NOTIFY stateChanged)
    /* The monitors another program has the colours of. */
    Q_PROPERTY(QStringList others READ others NOTIFY stateChanged)
public:
    explicit SoliumNightLight(bool redacted)
        : SoliumServiceState(SoliumService::NightLight, redacted)
    {
    }
    bool isOn() const { return value("on").toBool(); }
    bool byHand() const { return value("byHand").toBool(); }
    bool scheduled() const { return value("scheduled").toBool(); }
    double temperature() const { return value("temperature").toDouble(); }
    double day() const { return value("day").toDouble(); }
    double now() const { return value("now").toDouble(); }
    QString from() const { return value("from").toString(); }
    QString to() const { return value("to").toString(); }
    QStringList others() const { return value("others").toStringList(); }
    /* On or off until the schedule's next change. */
    Q_INVOKABLE void setOn(bool on);
    /* The schedule's again. */
    Q_INVOKABLE void followSchedule();
    Q_INVOKABLE void setTemperature(double kelvins);
};

/* How the machine is held, and where: null for what it has no sensor for.
 * `tilt` is which way down is, of 1, on the screen's own axes: `tiltX` is 1
 * with the right edge down, `tiltY` with the bottom one, `tiltZ` lying on its
 * back. It and the two vectors under it are read at `sensors.motion_hz`. */
class SoliumSensors : public SoliumServiceState
{
    Q_OBJECT
    Q_PROPERTY(QVariant orientation READ orientation NOTIFY stateChanged)
    Q_PROPERTY(QVariant light READ light NOTIFY stateChanged)
    Q_PROPERTY(QString lightUnit READ lightUnit NOTIFY stateChanged)
    Q_PROPERTY(QVariant near READ near NOTIFY stateChanged)
    Q_PROPERTY(bool moving READ moving NOTIFY stateChanged)
    Q_PROPERTY(double tiltX READ tiltX NOTIFY stateChanged)
    Q_PROPERTY(double tiltY READ tiltY NOTIFY stateChanged)
    Q_PROPERTY(double tiltZ READ tiltZ NOTIFY stateChanged)
    Q_PROPERTY(QVariant acceleration READ acceleration NOTIFY stateChanged)
    Q_PROPERTY(QVariant rotation READ rotation NOTIFY stateChanged)
public:
    explicit SoliumSensors(bool redacted)
        : SoliumServiceState(SoliumService::Sensors, redacted)
    {
    }
    QVariant orientation() const { return value("orientation"); }
    QVariant light() const { return value("light"); }
    QString lightUnit() const { return value("lightUnit").toString(); }
    QVariant near() const { return value("near"); }
    /* Whether the lean is read here at all. */
    bool moving() const { return value("tiltX").isValid(); }
    double tiltX() const { return value("tiltX").toDouble(); }
    double tiltY() const { return value("tiltY").toDouble(); }
    double tiltZ() const { return value("tiltZ").toDouble(); }
    QVariant acceleration() const { return value("acceleration"); }
    QVariant rotation() const { return value("rotation"); }
};

/* The singleton a scene names: the session's, or, `redacted`, the lock's. */
SoliumServiceState *solium_service(SoliumService service, bool redacted);

/* Their names in a scene, their models and their rows' types. */
void solium_register_services();
void solium_name_services(class QQmlContext *context, bool redacted);
SoliumRows *solium_make_service_rows(int model);

#endif
