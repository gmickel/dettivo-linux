pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls
import QtTest
import Dettivo

TestCase {
    id: root
    name: "SettingsMicrophone"
    width: 1080
    height: 820
    visible: true
    when: windowShown

    function named(item, name) {
        if (item.Accessible && item.Accessible.name === name)
            return item;
        for (const child of item.children) {
            const found = named(child, name);
            if (found)
                return found;
        }
        return null;
    }

    function cleanup() {
        SettingsUi.advanced = false;
    }

    function test_microphone_picker_selects_refreshes_and_keeps_disconnected_device() {
        const settings = createTemporaryObject(settingsC, root);
        const page = createTemporaryObject(generalC, root, {
            settings: settings,
            width: 1080,
            height: 820
        });
        waitForRendering(page);

        // Entering General refreshes the enumerated microphone list once.
        compare(settings.refreshCount, 1);

        const row = page.rowFor(page, "audio.input_device");
        verify(row !== null);
        compare(row.kind, "choice");
        compare(row.choices, ["", "alsa_input.desk", "alsa_input.headset"]);
        compare(row.choiceLabels, ["System default (Desk Mic)", "Desk Mic", "USB Headset"]);

        const box = named(row, "audio.input_device");
        verify(box !== null);
        compare(box.currentIndex, 0);
        compare(box.displayText, "System default (Desk Mic)");

        // Selecting a specific microphone writes its PipeWire node name.
        box.activated(2);
        compare(settings.value("audio.input_device"), "alsa_input.headset");
        compare(box.currentIndex, 2);
        compare(box.displayText, "USB Headset");

        // Selecting System default writes empty string.
        box.activated(0);
        compare(settings.value("audio.input_device"), "");
        compare(box.currentIndex, 0);

        // Clicking Refresh microphones invokes refreshInputDevices().
        const refresh = named(row, "Refresh microphones");
        verify(refresh !== null);
        verify(refresh.enabled);
        mouseClick(refresh);
        compare(settings.refreshCount, 2);

        // A pinned disconnected microphone stays visible without overwriting config.
        settings.values = Object.assign({}, settings.values, {
            "audio.input_device": "bluez_input.dead_headset"
        });
        settings.inputDeviceValues = ["", "alsa_input.desk", "bluez_input.dead_headset"];
        settings.inputDeviceLabels = ["System default (Focusrite Scarlett 2i2 3rd Gen Analog Stereo)", "Desk Mic", "bluez_input.dead_headset (disconnected)"];
        settings.revision++;
        waitForRendering(page);
        compare(box.currentIndex, 2);
        compare(box.displayText, "bluez_input.dead_headset (disconnected)");
        compare(settings.value("audio.input_device"), "bluez_input.dead_headset");

        // Long device names stay capped at Theme.settingsControlWidth, widen the popup,
        // and expose the full text in ToolTip.
        box.activated(0);
        waitForRendering(page);
        compare(box.displayText, "System default (Focusrite Scarlett 2i2 3rd Gen Analog Stereo)");
        compare(box.width, Theme.settingsControlWidth);
        compare(box.ToolTip.text, "System default (Focusrite Scarlett 2i2 3rd Gen Analog Stereo)");
        verify(box.popup.width > box.width);

        // A daemon refusal reverts the ComboBox to the confirmed setting instead of keeping the rejected pick.
        settings.reject = true;
        box.activated(1);
        waitForRendering(page);
        compare(settings.value("audio.input_device"), "");
        compare(box.currentIndex, 0);
        settings.reject = false;

        // Environment lock disables the picker and Reset, while Refresh remains available.
        settings.locked = true;
        settings.revision++;
        compare(row.controlItem.enabled, false);
        compare(named(row, "Reset audio.input_device to default").enabled, false);
        compare(refresh.enabled, true);
    }

    Component {
        id: generalC
        GeneralSection {}
    }

    Component {
        id: settingsC
        QtObject {
            property int revision: 0
            property string notice: ""
            property bool registryLoaded: true
            property bool locked: false
            property bool reject: false
            property int refreshCount: 0
            property var inputDeviceValues: ["", "alsa_input.desk", "alsa_input.headset"]
            property var inputDeviceLabels: ["System default (Desk Mic)", "Desk Mic", "USB Headset"]
            property var values: ({
                    "audio.input_device": ""
                })
            signal errorChanged(string key)

            function refreshInputDevices() {
                refreshCount++;
            }
            function value(key) {
                return values[key] === undefined ? "" : values[key];
            }
            function text(key) {
                return String(value(key));
            }
            function lockedBy(key) {
                return locked ? "DETTIVO_AUDIO_INPUT_DEVICE" : "";
            }
            function error(key) {
                return reject ? "Device not found" : "";
            }
            function writesBlock(section) {
                return "";
            }
            function defaultText(key) {
                return '""';
            }
            function set(key, value) {
                if (reject) {
                    errorChanged(key);
                    return;
                }
                const next = Object.assign({}, values);
                next[key] = value;
                values = next;
                revision++;
            }
            function unset(key) {
                set(key, "");
            }
        }
    }
}
