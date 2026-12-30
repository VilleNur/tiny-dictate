import QtQuick
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.kde.plasma.core as PlasmaCore
import org.kde.plasma.components as PlasmaComponents

// Lightweight native Plasma 6 OSD pill that appears ONLY while listening/finalizing.
// Loaded lazily via Loader in main.qml so it consumes 0 bytes/CPU when disabled or idle.
PlasmaCore.Dialog {
    id: hud
    required property var applet

    readonly property bool isListening: applet.dictationState === "listening"
    readonly property string liveText: {
        const parts = [applet.partialCommitted, applet.partialOpen, applet.partialTail]
            .filter(s => s && s.length > 0)
        return parts.join(" ")
    }

    type: PlasmaCore.Dialog.OnScreenDisplay
    location: PlasmaCore.Types.Floating
    flags: Qt.WindowDoesNotAcceptFocus | Qt.FramelessWindowHint | Qt.WindowStaysOnTopHint
    outputOnly: true
    visible: true

    x: Math.round((Screen.width - width) / 2)
    y: Math.round(Screen.height - height - Kirigami.Units.gridUnit * 5)

    mainItem: Item {
        implicitWidth: Math.min(Kirigami.Units.gridUnit * 28, Math.max(Kirigami.Units.gridUnit * 14, contentCol.implicitWidth + Kirigami.Units.largeSpacing * 2))
        implicitHeight: contentCol.implicitHeight + Kirigami.Units.mediumSpacing * 2

        ColumnLayout {
            id: contentCol
            anchors.fill: parent
            anchors.margins: Kirigami.Units.mediumSpacing
            spacing: Kirigami.Units.smallSpacing

            RowLayout {
                Layout.fillWidth: true
                spacing: Kirigami.Units.smallSpacing

                // Pulsing recording dot.
                Rectangle {
                    Layout.preferredWidth: 10
                    Layout.preferredHeight: 10
                    radius: 5
                    color: hud.isListening ? Kirigami.Theme.negativeTextColor : Kirigami.Theme.highlightColor

                    SequentialAnimation on opacity {
                        running: hud.isListening
                        loops: Animation.Infinite
                        NumberAnimation { from: 1.0; to: 0.25; duration: 500; easing.type: Easing.InOutQuad }
                        NumberAnimation { from: 0.25; to: 1.0; duration: 500; easing.type: Easing.InOutQuad }
                    }
                }

                // Compact 8-bar live audio waveform.
                RowLayout {
                    visible: hud.isListening
                    Layout.preferredWidth: 56
                    Layout.preferredHeight: 16
                    spacing: 2

                    Repeater {
                        model: applet.levelBars.slice(4)
                        delegate: Item {
                            required property real modelData
                            Layout.fillWidth: true
                            Layout.fillHeight: true

                            Rectangle {
                                anchors.centerIn: parent
                                width: parent.width
                                height: Math.max(3, parent.height * modelData)
                                radius: 1.5
                                color: Kirigami.Theme.negativeTextColor
                                opacity: 0.4 + 0.6 * modelData

                                Behavior on height {
                                    NumberAnimation { duration: 70 }
                                }
                            }
                        }
                    }
                }

                PlasmaComponents.Label {
                    textFormat: Text.PlainText
                    text: hud.isListening ? i18n("Listening…") : i18n("Finalizing…")
                    font.bold: true
                    Layout.fillWidth: true
                }

                // Language pill (detected or pinned).
                Rectangle {
                    radius: 4
                    color: Qt.rgba(Kirigami.Theme.highlightColor.r, Kirigami.Theme.highlightColor.g, Kirigami.Theme.highlightColor.b, 0.22)
                    implicitWidth: hudLang.implicitWidth + 10
                    implicitHeight: hudLang.implicitHeight + 4

                    PlasmaComponents.Label {
                        id: hudLang
                        anchors.centerIn: parent
                        textFormat: Text.PlainText
                        font.pixelSize: Kirigami.Theme.smallFont.pixelSize
                        font.bold: true
                        color: Kirigami.Theme.highlightColor
                        text: applet.partialLang.length > 0
                            ? applet.partialLang.toUpperCase()
                            : applet.shortLangLabel(applet.languageMode)
                    }
                }
            }

            PlasmaComponents.Label {
                visible: hud.liveText.length > 0
                Layout.fillWidth: true
                wrapMode: Text.WordWrap
                maximumLineCount: 2
                elide: Text.ElideLeft
                text: hud.liveText
                textFormat: Text.PlainText
            }
        }
    }
}
