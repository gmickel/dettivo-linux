pragma ComponentBehavior: Bound
import QtQuick
import QtTest
import Dettivo

// Settings / Polish (ADR 0111): the mode row's hint follows the mode and
// names Polish as recommended, and one row under it carries the cleanup
// model, its state in the caption, one action while it is not on disk,
// `Ready` once it is, and the switch that writes the rules-only value or
// restores the default.
TestCase {
    id: root
    name: "SettingsCleanupModel"
    width: 1080
    height: 820
    visible: true
    when: windowShown

    function named(item, name) {
        for (const child of item.children) {
            if (child.Accessible && child.Accessible.name === name)
                return child;
            const nested = named(child, name);
            if (nested)
                return nested;
        }
        return null;
    }

    function page(readiness) {
        const settings = createTemporaryObject(settingsC, root);
        const cleanup = createTemporaryObject(cleanupC, root, {
            readiness: readiness
        });
        const polish = createTemporaryObject(polishC, root, {
            settings: settings,
            cleanup: cleanup,
            width: 1080,
            height: 820
        });
        waitForRendering(polish);
        // The row on its own, shown, so a chip's visibility is its own.
        const row = createTemporaryObject(rowC, root, {
            settings: settings,
            cleanup: cleanup,
            width: 900
        });
        waitForRendering(row);
        return {
            settings: settings,
            cleanup: cleanup,
            polish: polish,
            row: row
        };
    }

    function test_the_mode_hint_follows_the_mode() {
        const p = page("ready");
        const mode = p.polish.rowFor(p.polish, "dictation.mode");
        verify(mode.hint.startsWith("recommended"), mode.hint);
        p.settings.set("dictation.mode", "raw");
        verify(mode.hint.includes("engine's words"), mode.hint);
        p.settings.set("dictation.mode", "enhanced");
        verify(mode.hint.includes("language model"), mode.hint);
    }

    function test_a_missing_model_offers_one_download_and_names_the_rules() {
        const p = page("missing");
        // The row is an everyday control: Simple mode shows it.
        const inPage = p.polish.rowFor(p.polish, "polish.cleanup_model");
        verify(inPage, "Settings / Polish has no cleanup row");
        compare(SettingsUi.advanced, false);
        verify(inPage.visible, "Simple mode hides the cleanup row");
        compare(p.cleanup.modelId, "dettivo-cleanup-v1");
        compare(p.row.actionLabel, "Download · 67 MB");
        verify(p.row.caption.includes("Polish runs its rules"), p.row.caption);
        p.row.actionClicked();
        compare(p.cleanup.downloads, 1);
        p.cleanup.readiness = "queued";
        compare(p.row.actionLabel, "Cancel");
        verify(p.row.caption.startsWith("queued"), p.row.caption);
        p.cleanup.readiness = "downloading";
        compare(p.row.actionLabel, "Cancel");
        compare(p.row.caption, "downloading, 40 %");
        p.row.actionClicked();
        compare(p.cleanup.cancels, 1);
        // An id the catalogue does not list has nothing to fetch.
        p.cleanup.readiness = "unlisted";
        compare(p.row.actionLabel, "");
        verify(p.row.caption.includes("not a catalogue model"), p.row.caption);
    }

    function test_a_ready_model_shows_ready_and_the_switch_writes_the_key() {
        const p = page("ready");
        compare(p.row.actionLabel, "");
        const chip = named(p.row, "Ready · 67 MB");
        verify(chip && chip.visible, "no Ready chip");
        const toggle = named(p.row, "polish.cleanup_model switch");
        verify(toggle, "no switch");
        toggle.toggled(false);
        compare(p.settings.value("polish.cleanup_model"), "");
        compare(p.cleanup.modelId, "");
        compare(p.row.caption, "off: Polish runs its rules");
        verify(!chip.visible);
        toggle.toggled(true);
        compare(p.settings.lastUnset, "polish.cleanup_model");
        compare(p.cleanup.modelId, "dettivo-cleanup-v1");
    }

    // A failure outranks the partial file it leaves, and a quarantined
    // file without a stored error still reads as failed, so the caption
    // and the button always agree.
    function test_a_failure_offers_retry_and_says_so() {
        const p = page("partial");
        compare(p.row.actionLabel, "Resume");
        verify(p.row.caption.startsWith("download paused"), p.row.caption);
        p.cleanup.error = "connection reset";
        compare(p.row.actionLabel, "Retry");
        compare(p.row.caption, "download failed: connection reset");
        p.cleanup.error = "";
        p.cleanup.readiness = "quarantined";
        compare(p.row.actionLabel, "Retry");
        verify(p.row.caption.includes("did not verify"), p.row.caption);
        p.row.actionClicked();
        compare(p.cleanup.downloads, 1);
    }

    Component {
        id: polishC

        PolishSection {}
    }

    Component {
        id: rowC

        CleanupModelRow {}
    }

    Component {
        id: cleanupC

        QtObject {
            property string modelId: ""
            property string readiness: ""
            readonly property bool ready: readiness === "ready"
            property double progress: 0.4
            property string size: "67 MB"
            property string error: ""
            property int downloads: 0
            property int cancels: 0
            function refresh() {
            }
            function download() {
                downloads++;
            }
            function cancel() {
                cancels++;
            }
        }
    }

    Component {
        id: settingsC

        QtObject {
            property int revision: 0
            property string notice: ""
            property bool registryLoaded: true
            property string lastUnset: ""
            property var values: ({
                    "dictation.mode": "deterministic_polish",
                    "polish.cleanup_model": "dettivo-cleanup-v1"
                })
            signal errorChanged(string key)
            function pending(key) {
                return false;
            }
            function value(key) {
                return values[key] === undefined ? "" : values[key];
            }
            function text(key) {
                return String(value(key));
            }
            function lockedBy(key) {
                return "";
            }
            function error(key) {
                return "";
            }
            function writesBlock(section) {
                return "";
            }
            function defaultText(key) {
                return key === "polish.cleanup_model" ? "dettivo-cleanup-v1" : "";
            }
            function set(key, value) {
                const next = Object.assign({}, values);
                next[key] = value;
                values = next;
                revision++;
            }
            function unset(key) {
                lastUnset = key;
                set(key, defaultText(key));
            }
        }
    }
}
