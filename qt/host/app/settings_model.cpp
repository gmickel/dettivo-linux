#include "settings_model.h"

#include "config_binding.h"
#include "settings_keys.h"

#include <QClipboard>
#include <QDesktopServices>
#include <QGuiApplication>
#include <QJSValue>
#include <QJsonObject>
#include <QJsonValue>
#include <QProcessEnvironment>
#include <QUrl>

namespace dettivo {

SettingsModel::SettingsModel(DaemonLink *link, ConfigBinding *config, QObject *parent)
    : QObject(parent), m_link(link), m_config(config)
{
    if (m_config != nullptr) {
        connect(m_config, &ConfigBinding::changed, this, [this]() {
            ++m_revision;
            rebuildInputDevices();
            emit changed();
        });
        connect(m_config, &ConfigBinding::setFailed, this, [this](const QString &key, const QString &message) {
            m_errors.insert(key, message);
            emit errorChanged(key);
        });
    }
    if (m_link != nullptr) {
        connect(m_link, &DaemonLink::connectedChanged, this, &SettingsModel::onConnected);
        connect(m_link, &DaemonLink::notification, this, &SettingsModel::handleNotification);
    }
    rebuildInputDevices();
}

void SettingsModel::start()
{
    setActive(true);
}

void SettingsModel::setActive(bool active)
{
    if (m_active == active)
        return;
    m_active = active;
    if (m_link != nullptr && m_link->connected())
        onConnected(true);
}

void SettingsModel::onConnected(bool connected)
{
    if (!connected || !m_active)
        return;
    readRegistry();
    readPath();
    refreshInputDevices();
}

void SettingsModel::readRegistry()
{
    m_link->call(QStringLiteral("config.keys"), QJsonObject(), [this](const QJsonObject &result, const QJsonObject &error) {
        if (error.isEmpty())
            applyRegistry(result.value(QStringLiteral("keys")).toArray());
    });
}

void SettingsModel::readPath()
{
    m_link->call(QStringLiteral("config.path"), QJsonObject(), [this](const QJsonObject &result, const QJsonObject &error) {
        if (!error.isEmpty())
            return;
        const QString path = result.value(QStringLiteral("config")).toString();
        if (path == m_configPath)
            return;
        m_configPath = path;
        emit pathChanged();
    });
}

void SettingsModel::applyRegistry(const QJsonArray &keys)
{
    m_registry.clear();
    for (const QJsonValue &v : keys) {
        const QJsonObject k = v.toObject();
        m_registry.insert(k.value(QStringLiteral("key")).toString(),
                          {k.value(QStringLiteral("section")).toString(), k.value(QStringLiteral("kind")).toString(),
                           k.value(QStringLiteral("doc")).toString(), k.value(QStringLiteral("default")).toVariant()});
    }
    emit registryChanged();
}

void SettingsModel::refreshInputDevices()
{
    if (m_link == nullptr || !m_link->connected())
        return;
    m_link->call(QStringLiteral("audio.devices"), QJsonObject(),
                 [this](const QJsonObject &result, const QJsonObject &error) {
                     if (error.isEmpty())
                         applyInputDevices(result);
                 });
}

void SettingsModel::applyInputDevices(const QJsonObject &result)
{
    m_defaultSource = result.value(QStringLiteral("default_source")).toString();
    m_inputDevices.clear();
    m_monitorDescriptions.clear();
    for (const QJsonValue &v : result.value(QStringLiteral("devices")).toArray()) {
        const QJsonObject obj = v.toObject();
        const QString name = obj.value(QStringLiteral("name")).toString();
        if (name.isEmpty())
            continue;
        const QString desc = obj.value(QStringLiteral("description")).toString().trimmed();
        if (obj.value(QStringLiteral("kind")).toString() != QStringLiteral("source")) {
            m_monitorDescriptions.insert(name, desc);
            if (m_defaultSource.isEmpty() && obj.value(QStringLiteral("is_default")).toBool())
                m_defaultSource = name;
            continue;
        }
        m_inputDevices.append({name, desc, obj.value(QStringLiteral("is_default")).toBool()});
    }
    rebuildInputDevices();
}

void SettingsModel::rebuildInputDevices()
{
    QString defaultDesc;
    for (const InputDevice &d : m_inputDevices) {
        if ((!m_defaultSource.isEmpty() && d.name == m_defaultSource) || d.isDefault) {
            defaultDesc = d.description.isEmpty() ? d.name : d.description;
            if (!m_defaultSource.isEmpty() && d.name == m_defaultSource)
                break;
        }
    }

    if (defaultDesc.isEmpty() && !m_defaultSource.isEmpty() && m_monitorDescriptions.contains(m_defaultSource)) {
        const QString desc = m_monitorDescriptions.value(m_defaultSource);
        defaultDesc = tr("%1 · monitor").arg(desc.isEmpty() ? m_defaultSource : desc);
    }

    QHash<QString, int> labelCounts;
    for (const InputDevice &d : m_inputDevices)
        ++labelCounts[d.description.isEmpty() ? d.name : d.description];

    QStringList values;
    QStringList labels;
    values.append(QString());
    labels.append(defaultDesc.isEmpty() ? tr("System default") : tr("System default (%1)").arg(defaultDesc));

    for (const InputDevice &d : m_inputDevices) {
        values.append(d.name);
        const QString base = d.description.isEmpty() ? d.name : d.description;
        if (labelCounts.value(base) > 1 && base != d.name)
            labels.append(tr("%1 (%2)").arg(base, d.name));
        else
            labels.append(base);
    }

    const QString pinned = text(QStringLiteral("audio.input_device"));
    if (!pinned.isEmpty() && !values.contains(pinned)) {
        values.append(pinned);
        if (m_monitorDescriptions.contains(pinned)) {
            const QString desc = m_monitorDescriptions.value(pinned);
            labels.append(tr("%1 (monitor)").arg(desc.isEmpty() ? pinned : desc));
        } else {
            labels.append(tr("%1 (disconnected)").arg(pinned));
        }
    }

    if (values == m_inputDeviceValues && labels == m_inputDeviceLabels)
        return;
    m_inputDeviceValues = values;
    m_inputDeviceLabels = labels;
    emit inputDevicesChanged();
}

void SettingsModel::applySample()
{
    m_configPath = QStringLiteral("~/.config/dettivo/config.toml");
    emit pathChanged();
    applyInputDevices({
        {QStringLiteral("pipewire"), true},
        {QStringLiteral("default_source"), QStringLiteral("alsa_input.usb-shure-mv7")},
        {QStringLiteral("devices"),
         QJsonArray{
             QJsonObject{{QStringLiteral("name"), QStringLiteral("alsa_input.usb-shure-mv7")},
                         {QStringLiteral("description"), QStringLiteral("Shure MV7")},
                         {QStringLiteral("kind"), QStringLiteral("source")},
                         {QStringLiteral("is_default"), true}},
             QJsonObject{{QStringLiteral("name"), QStringLiteral("alsa_input.pci-0000_00_1f.3.analog-stereo")},
                         {QStringLiteral("description"), QStringLiteral("Built-in Audio Analog Stereo")},
                         {QStringLiteral("kind"), QStringLiteral("source")},
                         {QStringLiteral("is_default"), false}},
         }},
    });
}

QVariant SettingsModel::value(const QString &key) const
{
    return m_config != nullptr ? m_config->value(key) : QVariant();
}

QString SettingsModel::text(const QString &key) const
{
    const QVariant v = value(key);
    if (v.typeId() == QMetaType::QVariantMap) {
        QStringList parts;
        const QVariantMap map = v.toMap();
        for (auto it = map.cbegin(); it != map.cend(); ++it)
            parts.append(it.key() + QLatin1Char('=') + it.value().toString());
        return parts.join(QStringLiteral(", "));
    }
    return m_config != nullptr ? m_config->text(key) : QString();
}

QString SettingsModel::source(const QString &key) const
{
    return m_config != nullptr ? m_config->source(key) : QString();
}

QString SettingsModel::lockedBy(const QString &key) const
{
    return source(key) == QStringLiteral("environment") ? settings::environmentVariable(key) : QString();
}

QString SettingsModel::doc(const QString &key) const
{
    return m_registry.value(key).doc;
}

QString SettingsModel::kind(const QString &key) const
{
    return m_registry.value(key).kind;
}

QVariant SettingsModel::defaultValue(const QString &key) const
{
    return m_registry.value(key).defaultValue;
}

QString SettingsModel::defaultText(const QString &key) const
{
    if (!m_registry.contains(key))
        return {};
    return tomlValue(m_registry.value(key).defaultValue);
}

QString SettingsModel::error(const QString &key) const
{
    return m_errors.value(key);
}

void SettingsModel::set(const QString &key, const QVariant &value)
{
    if (key == QStringLiteral("dictation.vocabulary") || key == QStringLiteral("polish.transforms")) {
        // QML passes a JavaScript array as a QJSValue, which fromVariant
        // would turn into null.
        const QVariant plain = value.metaType() == QMetaType::fromType<QJSValue>() ? value.value<QJSValue>().toVariant() : value;
        writeList(key, {{QStringLiteral("key"), key}, {QStringLiteral("value"), QJsonValue::fromVariant(plain)}},
                  QStringLiteral("config.set"));
        return;
    }
    if (m_errors.remove(key) > 0)
        emit errorChanged(key);
    if (m_config != nullptr)
        m_config->set(key, value);
}

void SettingsModel::unset(const QString &key)
{
    if (key == QStringLiteral("dictation.vocabulary") || key == QStringLiteral("polish.transforms")) {
        writeList(key, {{QStringLiteral("key"), key}}, QStringLiteral("config.unset"));
        return;
    }
    if (m_errors.remove(key) > 0)
        emit errorChanged(key);
    if (m_link == nullptr || !m_link->connected()) {
        m_errors.insert(key, tr("The daemon is not connected."));
        emit errorChanged(key);
        return;
    }
    m_link->call(QStringLiteral("config.unset"), QJsonObject{{QStringLiteral("key"), key}},
                 [this, key](const QJsonObject &result, const QJsonObject &error) {
                     if (!error.isEmpty()) {
                         m_errors.insert(key, error.value(QStringLiteral("message")).toString());
                         emit errorChanged(key);
                         return;
                     }
                     if (m_config != nullptr) {
                         m_config->applyEntries({result});
                         m_config->refresh();
                     }
                 });
}

// A list editor builds its next value from the confirmed snapshot. Keep its
// controls locked through this write's own refresh, including reset and no-ops.
void SettingsModel::writeList(const QString &key, const QJsonObject &params, const QString &method)
{
    if (pending(key))
        return;
    if (m_errors.remove(key) > 0)
        emit errorChanged(key);
    if (m_link == nullptr || !m_link->connected()) {
        finishList(key, {{QStringLiteral("message"), tr("The daemon is not connected.")}});
        return;
    }
    m_pending.append(key);
    ++m_revision;
    emit changed();
    m_link->call(method, params, [this, key](const QJsonObject &result, const QJsonObject &error) {
        if (!error.isEmpty()) {
            finishList(key, error);
            return;
        }
        // set/unset return the authoritative entry. Preserve that acknowledgement
        // even if the following full refresh loses its connection.
        if (m_config != nullptr && result.value(QStringLiteral("key")).toString() == key)
            m_config->applyEntries({result});
        m_link->call(QStringLiteral("config.get"), {}, [this, key](const QJsonObject &snapshot, const QJsonObject &readError) {
            if (readError.isEmpty() && m_config != nullptr)
                m_config->applyEntries(snapshot.value(QStringLiteral("entries")).toArray());
            finishList(key, readError);
        });
    });
}

void SettingsModel::finishList(const QString &key, const QJsonObject &error)
{
    if (!error.isEmpty()) {
        m_errors.insert(key, error.value(QStringLiteral("message")).toString());
        emit errorChanged(key);
    }
    m_pending.removeAll(key);
    ++m_revision;
    emit changed();
}

QStringList SettingsModel::keysFor(const QString &section) const
{
    return settings::keysFor(section);
}

QString SettingsModel::tomlValue(const QVariant &value)
{
    switch (value.typeId()) {
    case QMetaType::Bool:
        return value.toBool() ? QStringLiteral("true") : QStringLiteral("false");
    case QMetaType::Int:
    case QMetaType::LongLong:
    case QMetaType::UInt:
    case QMetaType::ULongLong:
        return QString::number(value.toLongLong());
    case QMetaType::Double:
        return QString::number(value.toDouble());
    case QMetaType::QVariantList: {
        QStringList parts;
        for (const QVariant &item : value.toList())
            parts.append(tomlValue(item));
        return QLatin1Char('[') + parts.join(QStringLiteral(", ")) + QLatin1Char(']');
    }
    case QMetaType::QVariantMap: {
        QStringList parts;
        const QVariantMap map = value.toMap();
        for (auto it = map.cbegin(); it != map.cend(); ++it)
            parts.append(QLatin1Char('"') + it.key() + QStringLiteral("\" = ") + tomlValue(it.value()));
        return parts.isEmpty() ? QStringLiteral("{}") : QStringLiteral("{ ") + parts.join(QStringLiteral(", ")) + QStringLiteral(" }");
    }
    default: {
        QString s = value.toString();
        s.replace(QLatin1Char('\\'), QStringLiteral("\\\\")).replace(QLatin1Char('"'), QStringLiteral("\\\""));
        return QLatin1Char('"') + s + QLatin1Char('"');
    }
    }
}

QString SettingsModel::writesBlock(const QString &section) const
{
    // One line per table, the table name leading and the assignments after
    // it in row order, wrapped under the first assignment when a table has
    // more than a line holds, so the block reads like the file it describes.
    constexpr int kWidth = 92;
    constexpr int kColumn = 20;
    QStringList tables;
    QHash<QString, QStringList> entries;
    for (const QString &key : settings::keysFor(section)) {
        const QString table = settings::tableOf(key);
        if (!tables.contains(table))
            tables.append(table);
        const QVariant v = value(key);
        const QString rendered = v.isValid() ? tomlValue(v) : QStringLiteral("…");
        entries[table].append(settings::leafOf(key) + QStringLiteral(" = ") + rendered);
    }
    QStringList lines;
    for (const QString &table : tables) {
        QString line = (QLatin1Char('[') + table + QLatin1Char(']')).leftJustified(kColumn, QLatin1Char(' '));
        bool first = true;
        for (const QString &entry : entries.value(table)) {
            if (!first && line.length() + entry.length() + 4 > kWidth) {
                lines.append(line);
                line = QString(kColumn, QLatin1Char(' '));
            } else if (!first) {
                line += QStringLiteral("    ");
            }
            line += entry;
            first = false;
        }
        lines.append(line);
    }
    return lines.join(QLatin1Char('\n'));
}

void SettingsModel::openConfig()
{
    QString path = m_configPath;
    if (path.isEmpty())
        return;
    if (path.startsWith(QStringLiteral("~/")))
        path = QProcessEnvironment::systemEnvironment().value(QStringLiteral("HOME")) + path.mid(1);
    QDesktopServices::openUrl(QUrl::fromLocalFile(path));
}

void SettingsModel::copyText(const QString &text) const
{
    if (QClipboard *clipboard = QGuiApplication::clipboard())
        clipboard->setText(text);
}

void SettingsModel::setNotice(const QString &notice)
{
    if (m_notice == notice)
        return;
    m_notice = notice;
    emit noticeChanged();
}

void SettingsModel::handleNotification(const QString &topic, const QJsonObject &payload)
{
    if (topic != QStringLiteral("config.changed"))
        return;
    const int event = ++m_fileEvents;
    QStringList keys;
    for (const QJsonValue &k : payload.value(QStringLiteral("keys")).toArray()) {
        keys.append(k.toString());
        // A refusal of an earlier write no longer describes the file.
        if (m_errors.remove(keys.last()) > 0)
            emit errorChanged(keys.last());
    }
    if (!payload.value(QStringLiteral("ok")).toBool(true)) {
        if (m_config != nullptr)
            m_config->refresh();
        setNotice(tr("The file changed on disk and does not parse; the daemon keeps the last valid settings."));
        emit fileChanged(keys);
        return;
    }
    if (m_config == nullptr) {
        emit fileChanged(keys);
        return;
    }
    // The daemon answers a write before the event it raised, and the app
    // applies that answer, so a key whose refreshed value is the one already
    // held is the app's own write, not a change on disk.
    QHash<QString, QPair<QVariant, QString>> held;
    for (const QString &key : keys)
        held.insert(key, {m_config->value(key), m_config->source(key)});
    m_link->call(QStringLiteral("config.get"), QJsonObject(), [this, event, keys, held](const QJsonObject &snapshot, const QJsonObject &error) {
        if (!error.isEmpty())
            return;
        m_config->applyEntries(snapshot.value(QStringLiteral("entries")).toArray());
        QStringList moved;
        for (const QString &key : keys) {
            if (held.value(key) != qMakePair(m_config->value(key), m_config->source(key)))
                moved.append(key);
        }
        if (event == m_fileEvents)
            setNotice(moved.isEmpty() ? QString() : tr("The file changed on disk; %n value(s) refreshed.", nullptr, int(moved.size())));
        emit fileChanged(moved);
    });
}

}  // namespace dettivo
