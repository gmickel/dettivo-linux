// Dettivo style — ComboBox (R3). Reuses this directory's Popup and
// ItemDelegate styles for the dropdown rather than redrawing them.
pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Templates as T
import QtQuick.Window
import Dettivo

T.ComboBox {
    id: control

    implicitWidth: Math.max(implicitBackgroundWidth + leftInset + rightInset, implicitContentWidth + leftPadding + rightPadding)
    implicitHeight: Math.max(implicitBackgroundHeight + topInset + bottomInset, implicitContentHeight + topPadding + bottomPadding, implicitIndicatorHeight + topPadding + bottomPadding, Theme.controlHeight)

    padding: Theme.space2
    leftPadding: padding
    rightPadding: padding + (indicator ? indicator.width + spacing : 0)
    spacing: Theme.spacingXs

    font.family: Theme.fontFamily
    font.pixelSize: Theme.fontBaseSize

    readonly property string borderState: StyleHelpers.pickBorderState(false, control.visualFocus, control.hovered)
    readonly property real windowWidth: control.Window.width // qmllint disable missing-property
    readonly property bool displayTruncated: control.availableWidth > 0 && metrics.advanceWidth(control.displayText) > control.availableWidth

    FontMetrics {
        id: metrics
        font: control.font
    }

    function popupWidth() {
        let widest = control.width;
        const pad = Theme.space2 * 2 + Theme.panelPadding * 2 + Theme.space3;
        for (let i = 0; i < control.count; ++i)
            widest = Math.max(widest, Math.ceil(metrics.advanceWidth(control.textAt(i))) + pad);
        const limit = control.windowWidth > 0 ? Math.max(control.width, control.windowWidth - Theme.space5) : widest;
        return Math.min(widest, limit);
    }

    Accessible.role: Accessible.ComboBox
    Accessible.name: control.displayText
    T.ToolTip.visible: control.hovered && control.displayTruncated
    T.ToolTip.text: control.displayText

    delegate: ItemDelegate {
        id: option
        required property var model
        required property int index

        width: ListView.view.width
        text: model[control.textRole]
        elideMode: Text.ElideMiddle
        highlighted: control.highlightedIndex === index
        hoverEnabled: control.hoverEnabled
        T.ToolTip.visible: option.hovered && option.textTruncated
        T.ToolTip.text: option.text
    }

    indicator: Icon {
        x: control.mirrored ? control.padding : control.width - width - control.padding
        y: control.topPadding + (control.availableHeight - height) / 2
        accessibleName: ""
        color: Theme.roleMutedText
        opacity: control.enabled ? 1.0 : 0.5
        size: Theme.iconSize
        source: "chevron-down"
    }

    contentItem: T.TextField {
        implicitHeight: contentHeight + topPadding + bottomPadding
        leftPadding: 0
        rightPadding: 0

        text: control.editable ? control.editText : control.displayText
        enabled: control.editable
        autoScroll: control.editable
        readOnly: control.down
        inputMethodHints: control.inputMethodHints
        validator: control.validator
        selectByMouse: control.selectTextByMouse

        font: control.font
        color: Theme.roleText
        selectionColor: StyleHelpers.selectionFillColor()
        selectedTextColor: Theme.roleText
        verticalAlignment: Text.AlignVCenter

        background: null
        // The box is the control: it carries the role and the name, and
        // its display text is not a second, nameless field.
        Accessible.ignored: true
    }

    background: Rectangle {
        implicitWidth: Theme.controlHeight * 5
        implicitHeight: Theme.controlHeight
        radius: Theme.radius

        color: Qt.tint(Theme.roleSurface, StyleHelpers.fillColor(control.down ? "Pressed" : "Normal"))
        border.width: StyleHelpers.borderWidth(control.borderState)
        border.color: StyleHelpers.borderColor(control.borderState)
        opacity: control.enabled ? 1.0 : 0.5
    }

    popup: Popup {
        margins: Theme.spacingSm
        x: control.width - width
        y: control.height + Theme.spacingXs
        width: control.popupWidth()
        height: Math.min(contentItem.implicitHeight, control.Window.height - topMargin - bottomMargin) // qmllint disable missing-property

        contentItem: ListView {
            clip: true
            implicitHeight: contentHeight
            model: control.delegateModel
            currentIndex: control.highlightedIndex
            highlightMoveDuration: Motion.duration(Motion.durationReveal)

            T.ScrollBar.vertical: ScrollBar {}
        }
    }
}
