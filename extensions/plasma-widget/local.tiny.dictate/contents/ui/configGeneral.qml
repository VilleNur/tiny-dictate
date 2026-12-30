import QtQuick
import QtQuick.Controls as QQC2
import org.kde.kirigami as Kirigami
import org.kde.kcmutils as KCM

KCM.SimpleKCM {
    property alias cfg_wsUrl: wsUrlField.text
    property alias cfg_binaryPath: binaryPathField.text
    property alias cfg_clickToggles: clickTogglesBox.checked
    property alias cfg_showLangBadge: showLangBadgeBox.checked
    property alias cfg_showHud: showHudBox.checked
    property alias cfg_handsFreeDefault: handsFreeDefaultBox.checked

    Kirigami.FormLayout {
        QQC2.TextField {
            id: wsUrlField
            Kirigami.FormData.label: i18n("Daemon WebSocket URL:")
            placeholderText: "ws://127.0.0.1:47153"
        }

        QQC2.TextField {
            id: binaryPathField
            Kirigami.FormData.label: i18n("tiny-dictate binary:")
            placeholderText: "tiny-dictate (or /path/to/tiny-dictate)"
        }

        QQC2.CheckBox {
            id: clickTogglesBox
            Kirigami.FormData.label: i18n("Panel behavior:")
            text: i18n("Left-click toggles dictation immediately (instead of opening popup)")
        }

        QQC2.CheckBox {
            id: showLangBadgeBox
            text: i18n("Show compact language badge (AUTO / FI / EN) in horizontal panels")
        }

        QQC2.CheckBox {
            id: showHudBox
            text: i18n("Show floating HUD overlay pill while listening")
        }

        QQC2.CheckBox {
            id: handsFreeDefaultBox
            text: i18n("Enable hands-free end-of-turn auto-stop by default")
        }
    }
}
