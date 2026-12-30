import QtQuick
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.kde.plasma.components as PlasmaComponents

Item {
    id: compact
    required property var applet

    readonly property bool isListening: applet.dictationState === "listening"
    readonly property bool isFinalizing: applet.dictationState === "finalizing"
    readonly property bool isOffline: !applet.connected
    readonly property bool showBadge: applet.cfg.showLangBadge && !applet.vertical

    implicitWidth: row.implicitWidth + Kirigami.Units.smallSpacing * 2
    implicitHeight: row.implicitHeight

    Layout.minimumWidth: applet.vertical ? Kirigami.Units.iconSizes.smallMedium : implicitWidth
    Layout.minimumHeight: applet.vertical ? implicitHeight : Kirigami.Units.iconSizes.smallMedium
    Layout.preferredWidth: implicitWidth
    Layout.preferredHeight: implicitHeight

    MouseArea {
        anchors.fill: parent
        acceptedButtons: Qt.LeftButton | Qt.MiddleButton
        hoverEnabled: true

        onClicked: function(mouse) {
            if (mouse.button === Qt.MiddleButton) {
                if (applet.connected) applet.cycleLanguageMode()
                return
            }
            if (applet.cfg.clickToggles && applet.connected) {
                applet.toggleDictation()
            } else {
                applet.expanded = !applet.expanded
            }
        }
    }

    RowLayout {
        id: row
        anchors.centerIn: parent
        spacing: Math.round(Kirigami.Units.smallSpacing / 2)

        Item {
            Layout.preferredWidth: Kirigami.Units.iconSizes.smallMedium
            Layout.preferredHeight: Kirigami.Units.iconSizes.smallMedium

            Kirigami.Icon {
                anchors.fill: parent
                source: compact.isListening
                    ? "microphone-sensitivity-high-symbolic"
                    : "audio-input-microphone-symbolic"
                isMask: true
                color: compact.isListening
                    ? Kirigami.Theme.negativeTextColor
                    : compact.isFinalizing
                        ? Kirigami.Theme.highlightColor
                        : Kirigami.Theme.textColor
                opacity: compact.isOffline ? 0.45 : 1.0
            }

            // Pulsing recording dot while actively listening.
            Rectangle {
                visible: compact.isListening
                width: 7
                height: 7
                radius: 4
                color: Kirigami.Theme.negativeTextColor
                anchors.top: parent.top
                anchors.right: parent.right

                SequentialAnimation on opacity {
                    running: compact.isListening
                    loops: Animation.Infinite
                    NumberAnimation { from: 1.0; to: 0.25; duration: 550; easing.type: Easing.InOutQuad }
                    NumberAnimation { from: 0.25; to: 1.0; duration: 550; easing.type: Easing.InOutQuad }
                }
            }

            // Live mini audio level bar along the bottom edge while listening.
            Rectangle {
                visible: compact.isListening
                anchors.bottom: parent.bottom
                anchors.left: parent.left
                height: 2
                radius: 1
                width: Math.max(3, parent.width * applet.audioLevel)
                color: Kirigami.Theme.negativeTextColor

                Behavior on width {
                    NumberAnimation { duration: 70 }
                }
            }
        }

        // Compact language pill (AUTO / FI / EN) in horizontal panels.
        Rectangle {
            visible: compact.showBadge
            radius: 4
            color: compact.isListening
                ? Qt.rgba(Kirigami.Theme.negativeTextColor.r, Kirigami.Theme.negativeTextColor.g, Kirigami.Theme.negativeTextColor.b, 0.18)
                : Qt.rgba(Kirigami.Theme.textColor.r, Kirigami.Theme.textColor.g, Kirigami.Theme.textColor.b, 0.10)
            implicitWidth: badgeText.implicitWidth + 8
            implicitHeight: badgeText.implicitHeight + 3

            PlasmaComponents.Label {
                id: badgeText
                anchors.centerIn: parent
                textFormat: Text.PlainText
                text: compact.isOffline ? "OFF" : applet.shortLangLabel(applet.languageMode)
                font.pixelSize: Math.max(9, Math.round(Kirigami.Theme.smallFont.pixelSize * 0.9))
                font.bold: true
                color: compact.isListening
                    ? Kirigami.Theme.negativeTextColor
                    : Kirigami.Theme.textColor
                opacity: compact.isOffline ? 0.55 : 0.9
            }
        }
    }
}
