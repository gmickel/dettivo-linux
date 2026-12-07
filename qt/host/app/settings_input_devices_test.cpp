#include "config_binding.h"
#include "fake_link.h"
#include "settings_model.h"

#include <QJsonArray>
#include <QJsonObject>
#include <QSignalSpy>
#include <QTest>

using namespace dettivo;
using dettivo::test::FakeLink;

namespace {

QJsonObject device(const QString &name, const QString &description, const QString &kind, bool isDefault = false)
{
    return {{QStringLiteral("name"), name},
            {QStringLiteral("description"), description},
            {QStringLiteral("kind"), kind},
            {QStringLiteral("is_default"), isDefault}};
}

}  // namespace

class SettingsInputDevicesTest : public QObject {
    Q_OBJECT

private slots:
    void offlineAndUnavailableFallBackToSystemDefault()
    {
        SettingsModel offline(nullptr, nullptr);
        QCOMPARE(offline.inputDeviceValues(), QStringList{QString()});
        QCOMPARE(offline.inputDeviceLabels(), QStringList{QStringLiteral("System default")});

        FakeLink link;
        ConfigBinding config(&link);
        SettingsModel model(&link, &config);
        model.applyInputDevices({{QStringLiteral("pipewire"), false},
                                 {QStringLiteral("default_source"), QJsonValue::Null},
                                 {QStringLiteral("devices"), QJsonArray()}});
        QCOMPARE(model.inputDeviceValues(), QStringList{QString()});
        QCOMPARE(model.inputDeviceLabels(), QStringList{QStringLiteral("System default")});
    }

    void filtersMonitorsAndDisambiguatesDuplicateDescriptions()
    {
        FakeLink link;
        ConfigBinding config(&link);
        SettingsModel model(&link, &config);
        QSignalSpy spy(&model, &SettingsModel::inputDevicesChanged);

        const QJsonObject payload{
            {QStringLiteral("pipewire"), true},
            {QStringLiteral("default_source"), QStringLiteral("usb-a")},
            {QStringLiteral("devices"),
             QJsonArray{
                 device(QStringLiteral("speakers.monitor"), QStringLiteral("Monitor of Speakers"), QStringLiteral("sink_monitor"), false),
                 device(QStringLiteral("usb-a"), QStringLiteral("USB Microphone"), QStringLiteral("source"), true),
                 device(QStringLiteral("usb-b"), QStringLiteral("USB Microphone"), QStringLiteral("source"), false),
                 device(QStringLiteral("unnamed-mic"), QStringLiteral("   "), QStringLiteral("source"), false),
             }},
        };
        model.applyInputDevices(payload);
        QCOMPARE(spy.size(), 1);
        QCOMPARE(model.inputDeviceValues(),
                 (QStringList{QString(), QStringLiteral("usb-a"), QStringLiteral("usb-b"), QStringLiteral("unnamed-mic")}));
        QCOMPARE(model.inputDeviceLabels(),
                 (QStringList{QStringLiteral("System default (USB Microphone)"),
                              QStringLiteral("USB Microphone (usb-a)"),
                              QStringLiteral("USB Microphone (usb-b)"),
                              QStringLiteral("unnamed-mic")}));

        // Re-applying identical devices emits no redundant signal.
        model.applyInputDevices(payload);
        QCOMPARE(spy.size(), 1);
    }

    void preservesDisconnectedPinnedDeviceUntilUnpinned()
    {
        FakeLink link;
        ConfigBinding config(&link);
        SettingsModel model(&link, &config);

        config.applyEntries({QJsonObject{{QStringLiteral("key"), QStringLiteral("audio.input_device")},
                                         {QStringLiteral("value"), QStringLiteral("bluez_input.dead_headset")},
                                         {QStringLiteral("source"), QStringLiteral("file")}}});
        model.applyInputDevices({
            {QStringLiteral("pipewire"), true},
            {QStringLiteral("default_source"), QStringLiteral("usb-mic")},
            {QStringLiteral("devices"),
             QJsonArray{device(QStringLiteral("usb-mic"), QStringLiteral("Desk Mic"), QStringLiteral("source"), true)}},
        });

        QCOMPARE(model.inputDeviceValues(),
                 (QStringList{QString(), QStringLiteral("usb-mic"), QStringLiteral("bluez_input.dead_headset")}));
        QCOMPARE(model.inputDeviceLabels(),
                 (QStringList{QStringLiteral("System default (Desk Mic)"),
                              QStringLiteral("Desk Mic"),
                              QStringLiteral("bluez_input.dead_headset (disconnected)")}));

        // Resetting/unpinning via config removes the disconnected entry immediately.
        config.applyEntries({QJsonObject{{QStringLiteral("key"), QStringLiteral("audio.input_device")},
                                         {QStringLiteral("value"), QString()},
                                         {QStringLiteral("source"), QStringLiteral("default")}}});
        QCOMPARE(model.inputDeviceValues(), (QStringList{QString(), QStringLiteral("usb-mic")}));
        QCOMPARE(model.inputDeviceLabels(),
                 (QStringList{QStringLiteral("System default (Desk Mic)"), QStringLiteral("Desk Mic")}));

        // A connected pinned sink monitor is kept as "(monitor)", not "(disconnected)",
        // while staying absent once unpinned.
        model.applyInputDevices({
            {QStringLiteral("pipewire"), true},
            {QStringLiteral("default_source"), QStringLiteral("usb-mic")},
            {QStringLiteral("devices"),
             QJsonArray{device(QStringLiteral("usb-mic"), QStringLiteral("Desk Mic"), QStringLiteral("source"), true),
                        device(QStringLiteral("speakers.monitor"), QStringLiteral("Monitor of Speakers"),
                               QStringLiteral("sink_monitor"), false)}},
        });
        QCOMPARE(model.inputDeviceValues(), (QStringList{QString(), QStringLiteral("usb-mic")}));
        config.applyEntries({QJsonObject{{QStringLiteral("key"), QStringLiteral("audio.input_device")},
                                         {QStringLiteral("value"), QStringLiteral("speakers.monitor")},
                                         {QStringLiteral("source"), QStringLiteral("file")}}});
        QCOMPARE(model.inputDeviceValues(),
                 (QStringList{QString(), QStringLiteral("usb-mic"), QStringLiteral("speakers.monitor")}));
        QCOMPARE(model.inputDeviceLabels(),
                 (QStringList{QStringLiteral("System default (Desk Mic)"),
                              QStringLiteral("Desk Mic"),
                              QStringLiteral("Monitor of Speakers (monitor)")}));
    }

    void defaultMonitorSurfacesInSystemDefaultLabel()
    {
        FakeLink link;
        ConfigBinding config(&link);
        SettingsModel model(&link, &config);

        model.applyInputDevices({
            {QStringLiteral("pipewire"), true},
            {QStringLiteral("default_source"), QStringLiteral("speakers.monitor")},
            {QStringLiteral("devices"),
             QJsonArray{device(QStringLiteral("usb-mic"), QStringLiteral("Desk Mic"), QStringLiteral("source"), false),
                        device(QStringLiteral("speakers.monitor"), QStringLiteral("Monitor of Speakers"),
                               QStringLiteral("sink_monitor"), true)}},
        });
        QCOMPARE(model.inputDeviceValues(), (QStringList{QString(), QStringLiteral("usb-mic")}));
        QCOMPARE(model.inputDeviceLabels(),
                 (QStringList{QStringLiteral("System default (Monitor of Speakers · monitor)"),
                              QStringLiteral("Desk Mic")}));

        // Empty monitor description falls back to its PipeWire node name.
        model.applyInputDevices({
            {QStringLiteral("pipewire"), true},
            {QStringLiteral("default_source"), QStringLiteral("speakers.monitor")},
            {QStringLiteral("devices"),
             QJsonArray{device(QStringLiteral("speakers.monitor"), QStringLiteral("  "),
                               QStringLiteral("sink_monitor"), true)}},
        });
        QCOMPARE(model.inputDeviceValues(), QStringList{QString()});
        QCOMPARE(model.inputDeviceLabels(),
                 QStringList{QStringLiteral("System default (speakers.monitor · monitor)")});
    }

    void refreshCallsAudioDevicesAndSamplePopulatesOptions()
    {
        FakeLink link;
        ConfigBinding config(&link);
        SettingsModel model(&link, &config);

        link.answers.insert(
            QStringLiteral("audio.devices"),
            {{QStringLiteral("pipewire"), true},
             {QStringLiteral("default_source"), QStringLiteral("alsa_input.headset")},
             {QStringLiteral("devices"),
              QJsonArray{device(QStringLiteral("alsa_input.headset"), QStringLiteral("Headset Mic"), QStringLiteral("source"), true)}}});

        model.refreshInputDevices();
        QCOMPARE(link.calls.count(QStringLiteral("audio.devices")), 1);
        QCOMPARE(model.inputDeviceValues(), (QStringList{QString(), QStringLiteral("alsa_input.headset")}));
        QCOMPARE(model.inputDeviceLabels(),
                 (QStringList{QStringLiteral("System default (Headset Mic)"), QStringLiteral("Headset Mic")}));

        model.applySample();
        QVERIFY(model.inputDeviceValues().size() >= 3);
        QVERIFY(model.inputDeviceLabels().first().startsWith(QStringLiteral("System default (")));
    }
};

QTEST_GUILESS_MAIN(SettingsInputDevicesTest)
#include "settings_input_devices_test.moc"
