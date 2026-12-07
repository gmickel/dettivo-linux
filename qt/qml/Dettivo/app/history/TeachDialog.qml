pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls
import Dettivo

// Correct & teach (ADR 0107): what the engine wrote and what was said, one
// primary action. The daemon adds the heard words to the term's
// sounds_like in [dictation] vocabulary under its edit lock, keeping the
// file's comments, and the next take hears it. A refusal from the daemon
// (a limit, the term itself) lands under the fields, named.
Popup {
    id: root

    property var actions: null
    property string error: ""

    function openFor(text) {
        heard.text = "";
        term.text = "";
        root.error = "";
        sample.text = text;
        root.open();
        heard.forceActiveFocus();
    }

    function teach() {
        root.error = "";
        if (root.actions)
            root.actions.teach(heard.text, term.text);
    }

    modal: true
    padding: Theme.space5
    width: Theme.space8 * 8

    Connections {
        target: root.actions
        function onTaught(termText, heardText, change) {
            root.close();
        }
        function onFailed(action, reason) {
            if (action === "teach")
                root.error = reason;
        }
    }

    Column {
        width: root.availableWidth
        spacing: Theme.space4

        Accessible.role: Accessible.Dialog
        Accessible.name: qsTr("Correct and teach dialog")

        Text {
            color: Theme.roleText
            font.family: Theme.fontFamily
            font.pixelSize: Theme.typeHeadingSize
            font.weight: Theme.typeEmphasisWeight
            text: qsTr("Correct a misheard word")
            Accessible.role: Accessible.Heading
            Accessible.name: qsTr("Correct a misheard word")
        }

        Text {
            id: sample
            color: Theme.roleMutedText
            elide: Text.ElideRight
            font.family: Theme.fontFamily
            font.pixelSize: Theme.typeBodySize
            maximumLineCount: 3
            width: parent.width
            wrapMode: Text.WordWrap
            Accessible.role: Accessible.StaticText
            Accessible.name: qsTr("Dictated text")
        }

        SectionLabel {
            leftPadding: 0
            text: qsTr("The engine wrote")
        }

        TextField {
            id: heard
            placeholderText: qsTr("clay")
            width: parent.width
            Accessible.name: qsTr("Heard words")
        }

        SectionLabel {
            leftPadding: 0
            text: qsTr("You said")
        }

        TextField {
            id: term
            placeholderText: qsTr("Clef")
            width: parent.width
            onAccepted: root.teach()
            Accessible.name: qsTr("Correct term")
        }

        Text {
            color: Theme.roleUrgent
            font.family: Theme.fontFamily
            font.pixelSize: Theme.typeBodySize
            text: root.error
            visible: root.error.length > 0
            width: parent.width
            wrapMode: Text.WordWrap
            Accessible.role: Accessible.StaticText
            Accessible.name: qsTr("Teach refused")
        }

        Row {
            anchors.right: parent.right
            spacing: Theme.space2

            Button {
                text: qsTr("Cancel")
                onClicked: root.close()
            }

            Button {
                enabled: root.actions !== null && heard.text.trim().length > 0 && term.text.trim().length > 0
                highlighted: true
                text: qsTr("Teach")
                onClicked: root.teach()
            }
        }
    }
}
