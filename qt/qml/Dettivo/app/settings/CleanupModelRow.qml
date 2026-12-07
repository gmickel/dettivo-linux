pragma ComponentBehavior: Bound
import QtQuick
import Dettivo

// The cleanup model Polish runs (ADR 0110, ADR 0111) as one row: its
// state in the caption, `Ready` once it is on disk, one action while it
// is not (download; cancel while it is queued or running; resume; retry),
// and the switch that turns the tagger off (`[polish] cleanup_model = ""`,
// the rules only) or back on (the key's default). `cleanup` is the host's
// CleanupModel.
SettingRow {
    id: root

    property var cleanup: null

    readonly property bool on: root.valueText.trim().length > 0
    readonly property string readiness: root.cleanup ? root.cleanup.readiness : ""
    readonly property bool ready: root.cleanup ? root.cleanup.ready : false
    readonly property string size: root.cleanup ? root.cleanup.size : ""
    readonly property string failure: root.cleanup ? root.cleanup.error : ""
    // A failure outranks the partial file it may leave: the action is the
    // retry the caption names.
    readonly property bool failed: root.readiness === "quarantined" || root.failure.length > 0
    readonly property string action: !root.on || root.ready || root.readiness === "unlisted" ? "" : root.readiness === "downloading" || root.readiness === "queued" ? "cancel" : root.failed ? "retry" : root.readiness === "partial" ? "resume" : root.readiness === "missing" ? "download" : ""

    actionLabel: ({
            "download": root.size.length > 0 ? qsTr("Download · %1").arg(root.size) : qsTr("Download"),
            "cancel": qsTr("Cancel"),
            "resume": qsTr("Resume"),
            "retry": qsTr("Retry")
        })[root.action] || ""
    // The drives' templates for a model's action, filled with its id.
    actionName: root.action === "cancel" ? qsTr("Cancel %1").arg(root.valueText.trim()) : root.action.length > 0 ? qsTr("Download %1").arg(root.valueText.trim()) : ""
    hint: {
        if (!root.on)
            return qsTr("off: Polish runs its rules");
        if (root.ready)
            return qsTr("runs on your CPU in tens of milliseconds");
        if (root.readiness === "downloading")
            return qsTr("downloading, %1 %").arg(Math.round((root.cleanup ? root.cleanup.progress : 0) * 100));
        if (root.readiness === "unlisted")
            return qsTr("%1 is not a catalogue model; Polish runs its rules").arg(root.valueText.trim());
        if (root.readiness === "queued")
            return qsTr("queued behind another download; Polish runs its rules until it lands");
        if (root.failure.length > 0)
            return qsTr("download failed: %1").arg(root.failure);
        if (root.readiness === "quarantined")
            return qsTr("download did not verify and was set aside; Polish runs its rules until a retry lands");
        if (root.readiness === "partial")
            return qsTr("download paused; Polish runs its rules until it finishes");
        return qsTr("not downloaded yet; Polish runs its rules until then");
    }
    key: "polish.cleanup_model"
    kind: "none"
    label: qsTr("Cleanup model")

    onActionClicked: {
        if (!root.cleanup)
            return;
        if (root.action === "cancel")
            root.cleanup.cancel();
        else
            root.cleanup.download();
    }

    // The key names the model the row reads; an empty key clears it.
    Binding {
        target: root.cleanup
        property: "modelId"
        value: root.valueText
        when: root.cleanup !== null
    }

    Component.onCompleted: {
        if (root.cleanup)
            root.cleanup.refresh();
    }

    Row {
        anchors.verticalCenter: parent ? parent.verticalCenter : undefined
        spacing: Theme.space3

        Chip {
            anchors.verticalCenter: parent.verticalCenter
            text: root.size.length > 0 ? qsTr("Ready · %1").arg(root.size) : qsTr("Ready")
            visible: root.on && root.ready
        }

        SettingSwitch {
            anchors.verticalCenter: parent.verticalCenter
            checked: root.on
            enabled: root.lockedBy.length === 0
            name: root.key
            onToggled: on => {
                if (!root.settings)
                    return;
                if (on)
                    root.settings.unset(root.key);
                else
                    root.settings.set(root.key, "");
            }
        }
    }

    Accessible.role: Accessible.ListItem
    Accessible.name: qsTr("%1 row").arg(root.key)
}
