import QtQuick
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.kde.plasma.components as PlasmaComponents
import org.kde.plasma.extras as PlasmaExtras
import "SummaryNav.js" as SummaryNav

PlasmaExtras.Representation {
    id: full
    required property var applet

    readonly property bool isListening: applet.dictationState === "listening"
    readonly property bool isFinalizing: applet.dictationState === "finalizing"
    readonly property bool isOffline: !applet.connected
    readonly property bool hasLiveText: applet.partialCommitted.length > 0 || applet.partialOpen.length > 0 || applet.partialTail.length > 0

    property int copiedEntryId: -1
    property int copiedAiPromptId: -1
    property int expandedEntryId: -1
    property int renamingEntryId: -1
    property string renamingFrom: ""
    property string renamingTo: ""
    property bool renamingLearnVoice: true
    property bool renamingCanLearn: false
    property string bookmarkDraft: ""
    property bool showLanguageManager: false
    property bool showSettings: false
    property bool showLiveAttachments: false
    property int expandedAttachmentsEntryId: -1
    property string langFilter: ""
    property bool confirmCancelArmed: false
    property bool confirmShutdownArmed: false
    property bool confirmClearHistory: false
    property int confirmDeleteId: -1

    function extractSpeakers(text) {
        if (!text) return []
        const seen = {}
        const result = []
        const re = /\*\*([^*\n:]{1,40}):\*\*/g
        let m
        while ((m = re.exec(text)) !== null) {
            const name = m[1].trim()
            if (name.length > 0 && !seen[name]) {
                seen[name] = true
                result.push(name)
            }
        }
        return result
    }

    function submitBookmark() {
        applet.addBookmark(bookmarkDraft.trim())
        bookmarkDraft = ""
    }

    function submitRename() {
        const toName = renamingTo.trim()
        if (renamingEntryId >= 0 && renamingFrom.length > 0 && toName.length > 0 && toName !== renamingFrom) {
            applet.renameSpeaker(renamingEntryId, renamingFrom, toName, renamingCanLearn && renamingLearnVoice)
        }
        renamingEntryId = -1
        renamingFrom = ""
        renamingTo = ""
        renamingCanLearn = false
    }

    readonly property var filteredCatalog: {
        const q = langFilter.trim().toLowerCase()
        const list = applet.catalog || []
        if (!q) return list
        return list.filter(item =>
            item.code.toLowerCase().includes(q) ||
            item.name.toLowerCase().includes(q) ||
            item.native.toLowerCase().includes(q)
        )
    }

    Timer {
        id: copiedResetTimer
        interval: 1200
        onTriggered: {
            full.copiedEntryId = -1
            full.copiedAiPromptId = -1
        }
    }

    Timer {
        id: confirmGuardTimer
        interval: 4000
        onTriggered: {
            full.confirmCancelArmed = false
            full.confirmShutdownArmed = false
        }
    }

    implicitWidth: Kirigami.Units.gridUnit * 22
    implicitHeight: Kirigami.Units.gridUnit * 27
    Layout.minimumWidth: Kirigami.Units.gridUnit * 19
    Layout.minimumHeight: Kirigami.Units.gridUnit * 21

    header: PlasmaExtras.PlasmoidHeading {
        RowLayout {
            anchors.fill: parent
            spacing: Kirigami.Units.smallSpacing

            Rectangle {
                Layout.preferredWidth: 9
                Layout.preferredHeight: 9
                radius: 5
                color: full.isOffline
                    ? Kirigami.Theme.disabledTextColor
                    : full.isListening
                        ? Kirigami.Theme.negativeTextColor
                        : full.isFinalizing
                            ? Kirigami.Theme.highlightColor
                            : Kirigami.Theme.positiveTextColor
            }

            PlasmaComponents.Label {
                textFormat: Text.PlainText
                text: full.showSettings
                    ? i18n("Settings")
                    : full.isOffline
                        ? i18n("Daemon Offline")
                        : full.isListening
                            ? i18n("Listening…")
                            : full.isFinalizing
                                ? i18n("Finalizing…")
                                : i18n("Sanelma")
                font.bold: true
                Layout.fillWidth: true
            }

            // Detected language chip (shows e.g. "FI 98%" in Auto-detect mode).
            Rectangle {
                visible: !full.showSettings && !full.isOffline && applet.lastDetectedLang.length > 0
                radius: 4
                color: Qt.rgba(Kirigami.Theme.highlightColor.r, Kirigami.Theme.highlightColor.g, Kirigami.Theme.highlightColor.b, 0.18)
                implicitWidth: detLabel.implicitWidth + 10
                implicitHeight: detLabel.implicitHeight + 4

                PlasmaComponents.Label {
                    id: detLabel
                    textFormat: Text.PlainText
                    anchors.centerIn: parent
                    font.pixelSize: Kirigami.Theme.smallFont.pixelSize
                    font.bold: true
                    color: Kirigami.Theme.highlightColor
                    text: applet.lastDetectedConfidence > 0
                        ? applet.lastDetectedLang.toUpperCase() + " " + Math.round(applet.lastDetectedConfidence * 100) + "%"
                        : applet.lastDetectedLang.toUpperCase()
                }
            }

            PlasmaComponents.ToolButton {
                visible: !full.isOffline
                checkable: true
                checked: full.showSettings
                icon.name: full.showSettings ? "go-previous-symbolic" : "configure-symbolic"
                PlasmaComponents.ToolTip.text: full.showSettings ? i18n("Back to Dictation") : i18n("Settings (Archive, Vocabulary, HUD, Shortcuts)")
                PlasmaComponents.ToolTip.visible: hovered
                onClicked: {
                    full.showSettings = !full.showSettings
                    if (full.showSettings) full.showLanguageManager = false
                }
            }

            PlasmaComponents.ToolButton {
                visible: !full.isOffline
                icon.name: "system-shutdown-symbolic"
                text: full.confirmShutdownArmed ? i18n("Confirm?") : ""
                display: full.confirmShutdownArmed
                    ? PlasmaComponents.AbstractButton.TextBesideIcon
                    : PlasmaComponents.AbstractButton.IconOnly
                PlasmaComponents.ToolTip.text: full.isListening
                    ? i18n("Click twice to stop daemon during an active recording")
                    : i18n("Stop Sanelma daemon")
                PlasmaComponents.ToolTip.visible: hovered
                onClicked: {
                    if (full.isListening && !full.confirmShutdownArmed) {
                        full.confirmShutdownArmed = true
                        confirmGuardTimer.restart()
                        return
                    }
                    full.confirmShutdownArmed = false
                    applet.shutdownDaemon()
                }
            }
        }
    }

    ColumnLayout {
        anchors.fill: parent
        anchors.margins: Kirigami.Units.smallSpacing
        spacing: Kirigami.Units.smallSpacing

        // Offline banner with 1-click daemon start.
        Rectangle {
            visible: full.isOffline
            Layout.fillWidth: true
            radius: 6
            color: Qt.rgba(Kirigami.Theme.neutralTextColor.r, Kirigami.Theme.neutralTextColor.g, Kirigami.Theme.neutralTextColor.b, 0.14)
            implicitHeight: offlineCol.implicitHeight + Kirigami.Units.mediumSpacing * 2

            ColumnLayout {
                id: offlineCol
                anchors.fill: parent
                anchors.margins: Kirigami.Units.mediumSpacing
                spacing: Kirigami.Units.smallSpacing

                PlasmaComponents.Label {
                    textFormat: Text.PlainText
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    text: i18n("Cannot reach Sanelma on %1.", applet.cfg.wsUrl || "ws://127.0.0.1:47153")
                    font.pixelSize: Kirigami.Theme.smallFont.pixelSize
                }

                PlasmaComponents.Button {
                    text: i18n("Start Daemon")
                    icon.name: "media-playback-start-symbolic"
                    onClicked: applet.startDaemon()
                }
            }
        }

        // Error banner if any daemon error occurred.
        Kirigami.InlineMessage {
            Layout.fillWidth: true
            visible: applet.lastError.length > 0
            type: Kirigami.MessageType.Error
            text: SummaryNav.escapeRichText(applet.lastError)
            showCloseButton: true
            onVisibleChanged: if (!visible) { applet.lastError = ""; visible = Qt.binding(() => applet.lastError.length > 0) }
        }

        // Informational note banner (e.g. older AI copies kept during delete).
        Kirigami.InlineMessage {
            Layout.fillWidth: true
            visible: applet.lastNotice.length > 0
            type: Kirigami.MessageType.Information
            text: SummaryNav.escapeRichText(applet.lastNotice)
            showCloseButton: true
            onVisibleChanged: if (!visible) { applet.lastNotice = ""; visible = Qt.binding(() => applet.lastNotice.length > 0) }
        }

        // Positive status banner (e.g. voiceprint saved, AI cleaned note saved).
        Kirigami.InlineMessage {
            Layout.fillWidth: true
            visible: applet.aiStatusMessage.length > 0
            type: Kirigami.MessageType.Positive
            text: SummaryNav.escapeRichText(applet.aiStatusMessage)
            showCloseButton: true
            onVisibleChanged: if (!visible) { applet.aiStatusMessage = ""; visible = Qt.binding(() => applet.aiStatusMessage.length > 0) }
        }

        // Unified Settings screen (replaces main body when gear icon is toggled).
        SettingsView {
            visible: full.showSettings && !full.isOffline
            Layout.fillWidth: true
            Layout.fillHeight: true
            applet: full.applet
        }

        // Active model download progress bar.
        Rectangle {
            visible: !full.showSettings && applet.downloadingCode.length > 0
            Layout.fillWidth: true
            radius: 6
            color: Qt.rgba(Kirigami.Theme.highlightColor.r, Kirigami.Theme.highlightColor.g, Kirigami.Theme.highlightColor.b, 0.12)
            implicitHeight: dlCol.implicitHeight + Kirigami.Units.smallSpacing * 2

            ColumnLayout {
                id: dlCol
                anchors.fill: parent
                anchors.margins: Kirigami.Units.smallSpacing
                spacing: 4

                RowLayout {
                    Layout.fillWidth: true
                    PlasmaComponents.Label {
                        textFormat: Text.PlainText
                        text: i18n("Downloading %1 (%2)…", applet.downloadingCode.toUpperCase(), applet.downloadingPack)
                        font.pixelSize: Kirigami.Theme.smallFont.pixelSize
                        Layout.fillWidth: true
                    }
                    PlasmaComponents.Label {
                        textFormat: Text.PlainText
                        text: applet.downloadPercent + "%"
                        font.pixelSize: Kirigami.Theme.smallFont.pixelSize
                        font.bold: true
                    }
                }

                PlasmaComponents.ProgressBar {
                    Layout.fillWidth: true
                    from: 0
                    to: 100
                    value: applet.downloadPercent
                }
            }
        }

        // Primary dictation controls.
        RowLayout {
            visible: !full.showSettings
            Layout.fillWidth: true
            spacing: Kirigami.Units.smallSpacing

            PlasmaComponents.Button {
                Layout.fillWidth: true
                enabled: !full.isOffline && !full.isFinalizing
                highlighted: !full.isListening
                icon.name: full.isListening
                    ? "media-playback-stop-symbolic"
                    : applet.settings.meeting_mode
                        ? "user-group-new-symbolic"
                        : "audio-input-microphone-symbolic"
                text: full.isListening
                    ? (applet.settings.meeting_mode ? i18n("Stop & Save Meeting") : i18n("Stop"))
                    : full.isFinalizing
                        ? i18n("Finalizing…")
                        : (applet.settings.meeting_mode ? i18n("Start Meeting") : i18n("Start Dictating"))
                onClicked: applet.toggleDictation()
            }

            PlasmaComponents.ToolButton {
                visible: full.isListening
                icon.name: "dialog-cancel-symbolic"
                text: full.confirmCancelArmed ? i18n("Discard?") : ""
                display: full.confirmCancelArmed
                    ? PlasmaComponents.AbstractButton.TextBesideIcon
                    : PlasmaComponents.AbstractButton.IconOnly
                PlasmaComponents.ToolTip.text: applet.settings.meeting_mode
                    ? i18n("Click twice to discard active meeting")
                    : i18n("Discard this recording")
                PlasmaComponents.ToolTip.visible: hovered
                onClicked: {
                    if (applet.settings.meeting_mode && !full.confirmCancelArmed) {
                        full.confirmCancelArmed = true
                        confirmGuardTimer.restart()
                        return
                    }
                    full.confirmCancelArmed = false
                    applet.cancelDictation()
                }
            }

            PlasmaComponents.ToolButton {
                enabled: !full.isOffline && !full.isListening
                checkable: true
                checked: !!applet.settings.meeting_mode
                icon.name: "user-group-properties-symbolic"
                PlasmaComponents.ToolTip.text: i18n("Meeting Mode (no time limit, saved without pasting)")
                PlasmaComponents.ToolTip.visible: hovered
                onToggled: applet.updateSettings({ meeting_mode: checked })
            }

            PlasmaComponents.ToolButton {
                enabled: !full.isOffline && !full.isListening && !full.isFinalizing && !applet.settings.meeting_mode
                checkable: true
                checked: !!applet.settings.auto_stop_on_eou
                icon.name: "chronometer-symbolic"
                PlasmaComponents.ToolTip.text: i18n("Hands-free auto-stop on end-of-turn")
                PlasmaComponents.ToolTip.visible: hovered
                onToggled: applet.updateSettings({ auto_stop_on_eou: checked })
            }
        }

        // Language mode selector: Auto-detect | FI | EN | ... | + Manage
        RowLayout {
            visible: !full.showSettings
            Layout.fillWidth: true
            spacing: 4
            enabled: !full.isOffline

            Flow {
                Layout.fillWidth: true
                spacing: 4

                PlasmaComponents.Button {
                    visible: applet.activeLanguages.length > 1 && applet.lidEnabled
                    checkable: true
                    checked: applet.languageMode.toLowerCase() === "auto"
                    icon.name: "languages-symbolic"
                    text: i18n("Auto-detect")
                    PlasmaComponents.ToolTip.text: i18n("Automatically detects speech across: %1", applet.activeLanguages.map(l => l.toUpperCase()).join(", "))
                    PlasmaComponents.ToolTip.visible: hovered
                    onClicked: applet.setLanguageMode("auto")
                }

                Repeater {
                    model: applet.activeLanguages
                    delegate: PlasmaComponents.Button {
                        required property string modelData
                        checkable: true
                        checked: applet.languageMode.toLowerCase() === modelData.toLowerCase()
                        text: modelData.toUpperCase()
                        onClicked: applet.setLanguageMode(modelData)
                    }
                }
            }

            PlasmaComponents.ToolButton {
                checkable: true
                checked: full.showLanguageManager
                icon.name: full.showLanguageManager ? "view-close-symbolic" : "list-add-symbolic"
                PlasmaComponents.ToolTip.text: i18n("Add or remove languages")
                PlasmaComponents.ToolTip.visible: hovered
                onToggled: {
                    full.showLanguageManager = checked
                    if (!checked) full.langFilter = ""
                }
            }
        }

        // Inline Manage Languages panel.
        Rectangle {
            visible: !full.showSettings && full.showLanguageManager && !full.isOffline
            Layout.fillWidth: true
            Layout.fillHeight: true
            radius: 6
            color: Qt.rgba(Kirigami.Theme.backgroundColor.r, Kirigami.Theme.backgroundColor.g, Kirigami.Theme.backgroundColor.b, 0.55)
            border.width: 1
            border.color: Qt.rgba(Kirigami.Theme.textColor.r, Kirigami.Theme.textColor.g, Kirigami.Theme.textColor.b, 0.14)

            ColumnLayout {
                anchors.fill: parent
                anchors.margins: Kirigami.Units.smallSpacing
                spacing: Kirigami.Units.smallSpacing

                PlasmaComponents.Label {
                    textFormat: Text.PlainText
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    font.pixelSize: Kirigami.Theme.smallFont.pixelSize
                    opacity: 0.75
                    text: i18n("Add languages to listen to simultaneously in Auto-detect mode (or pin individually). Packs marked Instant share an already downloaded model.")
                }

                PlasmaComponents.TextField {
                    Layout.fillWidth: true
                    placeholderText: i18n("Search languages (e.g. Swedish, de, ja)…")
                    text: full.langFilter
                    onTextChanged: full.langFilter = text
                }

                PlasmaComponents.ScrollView {
                    Layout.fillWidth: true
                    Layout.fillHeight: true

                    ListView {
                        clip: true
                        spacing: 4
                        model: full.filteredCatalog

                        delegate: Rectangle {
                            required property var modelData
                            width: ListView.view.width
                            radius: 5
                            color: modelData.active
                                ? Qt.rgba(Kirigami.Theme.highlightColor.r, Kirigami.Theme.highlightColor.g, Kirigami.Theme.highlightColor.b, 0.14)
                                : Qt.rgba(Kirigami.Theme.textColor.r, Kirigami.Theme.textColor.g, Kirigami.Theme.textColor.b, 0.05)
                            implicitHeight: langRow.implicitHeight + 10

                            RowLayout {
                                id: langRow
                                anchors.fill: parent
                                anchors.leftMargin: 8
                                anchors.rightMargin: 6
                                spacing: 6

                                ColumnLayout {
                                    Layout.fillWidth: true
                                    spacing: 1

                                    PlasmaComponents.Label {
                                        textFormat: Text.PlainText
                                        text: modelData.name + " (" + modelData.code.toUpperCase() + ")"
                                        font.bold: modelData.active
                                        font.pixelSize: Kirigami.Theme.smallFont.pixelSize
                                    }

                                    PlasmaComponents.Label {
                                        textFormat: Text.PlainText
                                        text: modelData.native + (modelData.downloaded ? " · Instant" : " · ~32 MiB")
                                        font.pixelSize: Math.max(9, Kirigami.Theme.smallFont.pixelSize - 1)
                                        opacity: 0.6
                                    }
                                }

                                PlasmaComponents.Button {
                                    visible: !modelData.active
                                    enabled: !full.isListening && applet.downloadingCode !== modelData.code
                                    text: applet.downloadingCode === modelData.code
                                        ? applet.downloadPercent + "%"
                                        : modelData.downloaded ? i18n("Add") : i18n("Get")
                                    icon.name: modelData.downloaded ? "list-add-symbolic" : "download-symbolic"
                                    onClicked: applet.addLanguage(modelData.code)
                                }

                                PlasmaComponents.ToolButton {
                                    visible: modelData.active
                                    enabled: !full.isListening && applet.activeLanguages.length > 1
                                    icon.name: "list-remove-symbolic"
                                    PlasmaComponents.ToolTip.text: SummaryNav.escapeRichText(i18n("Remove %1", modelData.name))
                                    PlasmaComponents.ToolTip.visible: hovered
                                    onClicked: applet.removeLanguage(modelData.code)
                                }
                            }
                        }
                    }
                }
            }
        }

        // Live waveform + streaming partial transcript card (only while actively listening/finalizing).
        Rectangle {
            visible: !full.showSettings && !full.showLanguageManager && (full.isListening || full.isFinalizing)
            Layout.fillWidth: true
            radius: 6
            color: Qt.rgba(Kirigami.Theme.backgroundColor.r, Kirigami.Theme.backgroundColor.g, Kirigami.Theme.backgroundColor.b, 0.55)
            border.width: 1
            border.color: full.isListening
                ? Qt.rgba(Kirigami.Theme.negativeTextColor.r, Kirigami.Theme.negativeTextColor.g, Kirigami.Theme.negativeTextColor.b, 0.5)
                : Qt.rgba(Kirigami.Theme.textColor.r, Kirigami.Theme.textColor.g, Kirigami.Theme.textColor.b, 0.12)
            implicitHeight: liveCol.implicitHeight + Kirigami.Units.mediumSpacing * 2

            ColumnLayout {
                id: liveCol
                anchors.fill: parent
                anchors.margins: Kirigami.Units.mediumSpacing
                spacing: Kirigami.Units.smallSpacing

                RowLayout {
                    visible: full.isListening
                    Layout.fillWidth: true
                    Layout.preferredHeight: 22
                    spacing: 3

                    Repeater {
                        model: applet.levelBars
                        delegate: Item {
                            required property real modelData
                            Layout.fillWidth: true
                            Layout.fillHeight: true

                            Rectangle {
                                anchors.centerIn: parent
                                width: parent.width
                                height: Math.max(3, parent.height * modelData)
                                radius: 2
                                color: Kirigami.Theme.negativeTextColor
                                opacity: 0.35 + 0.65 * modelData

                                Behavior on height {
                                    NumberAnimation { duration: 70 }
                                }
                            }
                        }
                    }
                }

                PlasmaComponents.Label {
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    maximumLineCount: 4
                    elide: Text.ElideRight
                    textFormat: Text.StyledText
                    text: {
                        if (!full.hasLiveText) {
                            return "<i style='opacity:0.6'>" + i18n("Speak in %1…",
                                applet.languageMode === "auto"
                                    ? applet.activeLanguages.map(l => l.toUpperCase()).join(" / ")
                                    : applet.languageMode.toUpperCase()) + "</i>"
                        }
                        const esc = s => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;")
                        const parts = []
                        if (applet.partialCommitted) parts.push(esc(applet.partialCommitted))
                        const provisional = [applet.partialOpen, applet.partialTail].filter(s => s.length > 0).join(" ")
                        if (provisional) parts.push("<i>" + esc(provisional) + "</i>")
                        return parts.join(" ")
                    }
                }

                // Live Meeting Bookmark bar (1-click timestamped highlight while recording).
                RowLayout {
                    visible: full.isListening
                    Layout.fillWidth: true
                    spacing: 4

                    PlasmaComponents.TextField {
                        Layout.fillWidth: true
                        placeholderText: i18n("Bookmark highlight note (optional)…")
                        text: full.bookmarkDraft
                        onTextChanged: full.bookmarkDraft = text
                        onAccepted: full.submitBookmark()
                    }

                    PlasmaComponents.Button {
                        icon.name: "bookmark-new-symbolic"
                        text: i18n("Mark")
                        PlasmaComponents.ToolTip.text: i18n("Drop timestamped ★ highlight into this recording")
                        PlasmaComponents.ToolTip.visible: hovered
                        onClicked: full.submitBookmark()
                    }
                }

                PlasmaComponents.Label {
                    textFormat: Text.PlainText
                    visible: full.isListening && applet.lastBookmarkText.length > 0
                    Layout.fillWidth: true
                    elide: Text.ElideRight
                    font.pixelSize: Kirigami.Theme.smallFont.pixelSize
                    font.bold: true
                    color: Kirigami.Theme.highlightColor
                    text: applet.lastBookmarkText
                }

                // Live Meeting Attachments bar (non-blocking Spectacle region capture, disk attach, clipboard paste).
                Flow {
                    visible: full.isListening
                    Layout.fillWidth: true
                    spacing: 4

                    PlasmaComponents.Button {
                        icon.name: "camera-photo-symbolic"
                        text: i18n("Capture")
                        PlasmaComponents.ToolTip.text: i18n("Capture a screen region via KDE Spectacle at the current meeting timestamp")
                        PlasmaComponents.ToolTip.visible: hovered
                        onClicked: applet.captureScreenshot(null)
                    }

                    PlasmaComponents.Button {
                        icon.name: "mail-attachment-symbolic"
                        text: i18n("Attach")
                        PlasmaComponents.ToolTip.text: i18n("Attach one or more images (PNG, JPEG, WebP) from disk")
                        PlasmaComponents.ToolTip.visible: hovered
                        onClicked: applet.attachImages(null)
                    }

                    PlasmaComponents.Button {
                        icon.name: "edit-paste-symbolic"
                        text: i18n("Paste")
                        PlasmaComponents.ToolTip.text: i18n("Paste image from Wayland clipboard")
                        PlasmaComponents.ToolTip.visible: hovered
                        onClicked: applet.pasteClipboardImage(null)
                    }

                    PlasmaComponents.Button {
                        checkable: true
                        checked: full.showLiveAttachments
                        icon.name: "view-preview-symbolic"
                        text: i18n("Attachments (%1)", (applet.liveAttachments || []).length)
                        onClicked: full.showLiveAttachments = !full.showLiveAttachments
                    }
                }

                AttachmentPanel {
                    visible: full.isListening && full.showLiveAttachments
                    Layout.fillWidth: true
                    applet: full.applet
                    entryId: null
                    attachmentsDir: applet.liveAttachmentsDir
                    attachments: applet.liveAttachments
                    allowAnalyze: true
                }
            }
        }

        // Recent history header.
        RowLayout {
            visible: !full.showSettings && !full.showLanguageManager
            Layout.fillWidth: true

            PlasmaComponents.Label {
                textFormat: Text.PlainText
                text: i18n("Recent Dictations")
                font.pixelSize: Kirigami.Theme.smallFont.pixelSize
                font.bold: true
                opacity: 0.7
                Layout.fillWidth: true
            }

            PlasmaComponents.ToolButton {
                visible: !full.isOffline && (!!applet.settings.archive_enabled || !!applet.settings.meeting_mode || (applet.settings.archive_dir || "").length > 0)
                icon.name: "folder-open-symbolic"
                PlasmaComponents.ToolTip.text: i18n("Open archive folder")
                PlasmaComponents.ToolTip.visible: hovered
                onClicked: applet.openArchiveFolder()
            }

            PlasmaComponents.ToolButton {
                visible: applet.history.count > 0 && !full.isOffline
                icon.name: "edit-clear-history-symbolic"
                PlasmaComponents.ToolTip.text: i18n("Clear unstarred history…")
                PlasmaComponents.ToolTip.visible: hovered
                onClicked: full.confirmClearHistory = !full.confirmClearHistory
            }
        }

        // Inline confirmation before clearing unstarred history.
        Rectangle {
            visible: !full.showSettings && !full.showLanguageManager && full.confirmClearHistory && applet.history.count > 0 && !full.isOffline
            Layout.fillWidth: true
            radius: 5
            color: Qt.rgba(Kirigami.Theme.negativeTextColor.r, Kirigami.Theme.negativeTextColor.g, Kirigami.Theme.negativeTextColor.b, 0.10)
            border.width: 1
            border.color: Qt.rgba(Kirigami.Theme.negativeTextColor.r, Kirigami.Theme.negativeTextColor.g, Kirigami.Theme.negativeTextColor.b, 0.35)
            implicitHeight: clearConfirmCol.implicitHeight + Kirigami.Units.smallSpacing * 2

            ColumnLayout {
                id: clearConfirmCol
                anchors.fill: parent
                anchors.margins: Kirigami.Units.smallSpacing
                spacing: 4

                PlasmaComponents.Label {
                    textFormat: Text.PlainText
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    font.pixelSize: Kirigami.Theme.smallFont.pixelSize
                    text: !!applet.settings.archive_enabled
                        ? i18n("Clear all unstarred entries from Recent Dictations? Starred entries and saved files stay intact.")
                        : i18n("Clear all unstarred entries from Recent Dictations? Autosave is off, so cleared texts cannot be recovered (starred entries stay).")
                }

                RowLayout {
                    Layout.fillWidth: true
                    spacing: 4

                    Item { Layout.fillWidth: true }

                    PlasmaComponents.Button {
                        text: i18n("Cancel")
                        onClicked: full.confirmClearHistory = false
                    }

                    PlasmaComponents.Button {
                        highlighted: true
                        text: i18n("Clear unstarred")
                        onClicked: {
                            full.confirmClearHistory = false
                            applet.clearHistory()
                        }
                    }
                }
            }
        }

        // Recent dictations list: click to expand & select, Star, Copy, Delete.
        PlasmaComponents.ScrollView {
            visible: !full.showSettings && !full.showLanguageManager
            Layout.fillWidth: true
            Layout.fillHeight: true

            ListView {
                id: historyView
                clip: true
                spacing: Kirigami.Units.smallSpacing
                model: applet.history

                PlasmaExtras.PlaceholderMessage {
                    anchors.centerIn: parent
                    width: parent.width - Kirigami.Units.largeSpacing * 2
                    visible: historyView.count === 0
                    iconName: "audio-input-microphone-symbolic"
                    text: i18n("No dictations yet")
                    explanation: i18n("Press Start Dictating or trigger your KDE shortcut.")
                }

                delegate: Rectangle {
                    id: historyItem
                    required property int entryId
                    required property double timestampMs
                    required property string lang
                    required property real confidence
                    required property string text
                    required property real durationSecs
                    required property int decodeMs
                    required property bool starred
                    required property string learnableSpeakers

                    readonly property bool isExpanded: full.expandedEntryId === historyItem.entryId
                    readonly property var speakers: historyItem.isExpanded ? full.extractSpeakers(historyItem.text) : []
                    readonly property var attBundle: applet.historyAttachments[String(historyItem.entryId)] || ({ dir: "", attachments: [], lastAiFingerprint: "" })
                    readonly property var entryAttachments: historyItem.attBundle.attachments || []
                    readonly property string entryAttachmentsDir: historyItem.attBundle.dir || ""
                    readonly property bool summaryOutdated: applet.isAiSummaryOutdated(historyItem.entryId)
                    readonly property var aiResult: applet.aiResults[String(historyItem.entryId)] || null
                    readonly property var aiVariants: historyItem.aiResult ? (historyItem.aiResult.variants || []) : []
                    readonly property bool aiIsComparison: !!(historyItem.aiResult && (historyItem.aiResult.isComparison === true || historyItem.aiVariants.length > 1))
                    readonly property var aiWarnings: historyItem.aiResult ? (historyItem.aiResult.warnings || []) : []
                    readonly property int aiSelectedIdx: historyItem.aiResult
                        ? Math.min(historyItem.aiResult.selectedIdx || 0, Math.max(0, historyItem.aiVariants.length - 1))
                        : 0
                    readonly property var selectedAiVariant: historyItem.aiVariants.length > 0
                        ? historyItem.aiVariants[historyItem.aiSelectedIdx]
                        : null
                    readonly property var selectedAiOpenQuestions: historyItem.selectedAiVariant
                        ? SummaryNav.findOpenQuestions(historyItem.selectedAiVariant.text || "")
                        : null
                    readonly property var selectedAiCitedAttachments: historyItem.selectedAiVariant
                        ? SummaryNav.resolveCitedAttachments(
                            historyItem.selectedAiVariant.text || "",
                            historyItem.entryAttachments,
                            historyItem.entryAttachmentsDir
                        )
                        : []

                    width: ListView.view.width
                    radius: 6
                    color: historyItem.isExpanded
                        ? Qt.rgba(Kirigami.Theme.highlightColor.r, Kirigami.Theme.highlightColor.g, Kirigami.Theme.highlightColor.b, 0.10)
                        : cardMouse.containsMouse
                            ? Qt.rgba(Kirigami.Theme.textColor.r, Kirigami.Theme.textColor.g, Kirigami.Theme.textColor.b, 0.10)
                            : Qt.rgba(Kirigami.Theme.textColor.r, Kirigami.Theme.textColor.g, Kirigami.Theme.textColor.b, 0.06)
                    border.width: historyItem.isExpanded || historyItem.starred ? 1 : 0
                    border.color: historyItem.isExpanded
                        ? Qt.rgba(Kirigami.Theme.highlightColor.r, Kirigami.Theme.highlightColor.g, Kirigami.Theme.highlightColor.b, 0.4)
                        : Qt.rgba(Kirigami.Theme.neutralTextColor.r, Kirigami.Theme.neutralTextColor.g, Kirigami.Theme.neutralTextColor.b, 0.35)
                    implicitHeight: itemCol.implicitHeight + Kirigami.Units.smallSpacing * 2

                    MouseArea {
                        id: cardMouse
                        anchors.fill: parent
                        hoverEnabled: true
                        cursorShape: Qt.PointingHandCursor
                        onClicked: {
                            full.expandedEntryId = historyItem.isExpanded ? -1 : historyItem.entryId
                        }
                    }

                    ColumnLayout {
                        id: itemCol
                        anchors.fill: parent
                        anchors.margins: Kirigami.Units.smallSpacing
                        spacing: 4

                        RowLayout {
                            Layout.fillWidth: true
                            spacing: 4

                            Rectangle {
                                radius: 3
                                color: Qt.rgba(Kirigami.Theme.highlightColor.r, Kirigami.Theme.highlightColor.g, Kirigami.Theme.highlightColor.b, 0.16)
                                implicitWidth: langLbl.implicitWidth + 8
                                implicitHeight: langLbl.implicitHeight + 2

                                PlasmaComponents.Label {
                                    id: langLbl
                                    textFormat: Text.PlainText
                                    anchors.centerIn: parent
                                    text: historyItem.lang.toUpperCase()
                                    font.pixelSize: Math.max(9, Kirigami.Theme.smallFont.pixelSize - 1)
                                    font.bold: true
                                    color: Kirigami.Theme.highlightColor
                                }
                            }

                            PlasmaComponents.Label {
                                textFormat: Text.PlainText
                                text: SummaryNav.formatHistoryTimestamp(historyItem.timestampMs, Date.now()) + " · " + SummaryNav.formatRecordingDuration(historyItem.durationSecs)
                                font.pixelSize: Kirigami.Theme.smallFont.pixelSize
                                opacity: 0.6
                                Layout.fillWidth: true
                            }

                            PlasmaComponents.ToolButton {
                                visible: historyItem.isExpanded && expandedText.selectedText.length > 0
                                icon.name: "edit-copy-symbolic"
                                text: i18n("Selection")
                                display: PlasmaComponents.AbstractButton.TextBesideIcon
                                onClicked: {
                                    applet.copyToClipboard(expandedText.selectedText)
                                    full.copiedEntryId = historyItem.entryId
                                    copiedResetTimer.restart()
                                }
                            }

                            PlasmaComponents.ToolButton {
                                icon.name: historyItem.starred ? "starred-symbolic" : "non-starred-symbolic"
                                PlasmaComponents.ToolTip.text: historyItem.starred ? i18n("Unstar") : i18n("Star (protect from Clear)")
                                PlasmaComponents.ToolTip.visible: hovered
                                onClicked: applet.toggleStar(historyItem.entryId)
                            }

                            PlasmaComponents.ToolButton {
                                icon.name: full.copiedAiPromptId === historyItem.entryId ? "checkmark-symbolic" : "document-edit-symbolic"
                                text: full.copiedAiPromptId === historyItem.entryId ? i18n("Prompt") : ""
                                display: full.copiedAiPromptId === historyItem.entryId
                                    ? PlasmaComponents.AbstractButton.TextBesideIcon
                                    : PlasmaComponents.AbstractButton.IconOnly
                                PlasmaComponents.ToolTip.text: i18n("Copy transcript wrapped in AI cleanup prompt")
                                PlasmaComponents.ToolTip.visible: hovered
                                onClicked: {
                                    applet.copyAiPrompt(historyItem.entryId)
                                    full.copiedAiPromptId = historyItem.entryId
                                    copiedResetTimer.restart()
                                }
                            }

                            PlasmaComponents.ToolButton {
                                visible: (applet.settings.ai_cleanup_command || "").trim().length > 0 && applet.aiCleaningId !== historyItem.entryId
                                enabled: applet.aiCleaningId < 0
                                icon.name: "run-build-symbolic"
                                PlasmaComponents.ToolTip.text: i18n("Run AI cleanup command and save Markdown")
                                PlasmaComponents.ToolTip.visible: hovered
                                onClicked: applet.cleanWithAi(historyItem.entryId)
                            }

                            PlasmaComponents.ToolButton {
                                visible: applet.aiCleaningId === historyItem.entryId
                                icon.name: "dialog-cancel-symbolic"
                                text: i18n("Cancel AI")
                                display: PlasmaComponents.AbstractButton.TextBesideIcon
                                PlasmaComponents.ToolTip.text: i18n("Cancel running AI cleanup")
                                PlasmaComponents.ToolTip.visible: hovered
                                onClicked: applet.cancelAiCleanup()
                            }

                            PlasmaComponents.ToolButton {
                                icon.name: full.copiedEntryId === historyItem.entryId ? "checkmark-symbolic" : "edit-copy-symbolic"
                                text: full.copiedEntryId === historyItem.entryId ? i18n("Copied") : ""
                                display: full.copiedEntryId === historyItem.entryId
                                    ? PlasmaComponents.AbstractButton.TextBesideIcon
                                    : PlasmaComponents.AbstractButton.IconOnly
                                PlasmaComponents.ToolTip.text: i18n("Copy full text to clipboard")
                                PlasmaComponents.ToolTip.visible: hovered
                                onClicked: {
                                    applet.copyToClipboard(historyItem.text)
                                    full.copiedEntryId = historyItem.entryId
                                    copiedResetTimer.restart()
                                }
                            }

                            PlasmaComponents.ToolButton {
                                icon.name: "edit-delete-symbolic"
                                PlasmaComponents.ToolTip.text: i18n("Delete entry…")
                                PlasmaComponents.ToolTip.visible: hovered
                                onClicked: {
                                    full.confirmDeleteId = full.confirmDeleteId === historyItem.entryId ? -1 : historyItem.entryId
                                }
                            }

                            PlasmaComponents.ToolButton {
                                icon.name: historyItem.isExpanded ? "go-up-symbolic" : "go-down-symbolic"
                                PlasmaComponents.ToolTip.text: historyItem.isExpanded ? i18n("Collapse") : i18n("Expand & select text")
                                PlasmaComponents.ToolTip.visible: hovered
                                onClicked: {
                                    full.expandedEntryId = historyItem.isExpanded ? -1 : historyItem.entryId
                                }
                            }
                        }

                        // Inline delete confirmation with clear separation between keeping files vs deleting them.
                        ColumnLayout {
                            visible: full.confirmDeleteId === historyItem.entryId
                            Layout.fillWidth: true
                            spacing: 4

                            PlasmaComponents.Label {
                                textFormat: Text.PlainText
                                Layout.fillWidth: true
                                wrapMode: Text.WordWrap
                                font.pixelSize: Kirigami.Theme.smallFont.pixelSize
                                text: i18n("Remove from list keeps all saved files. Delete files too removes the saved transcript, its attachments folder, and AI files.")
                            }

                            Flow {
                                Layout.fillWidth: true
                                spacing: 4

                                PlasmaComponents.Button {
                                    text: i18n("Remove from list")
                                    PlasmaComponents.ToolTip.text: i18n("Remove only from Recent Dictations; keeps all files on disk")
                                    PlasmaComponents.ToolTip.visible: hovered
                                    onClicked: {
                                        if (historyItem.isExpanded) full.expandedEntryId = -1
                                        full.confirmDeleteId = -1
                                        applet.deleteHistory(historyItem.entryId, false)
                                    }
                                }

                                PlasmaComponents.Button {
                                    highlighted: true
                                    text: i18n("Delete files too")
                                    PlasmaComponents.ToolTip.text: i18n("Delete saved transcript, attachments folder, and sibling AI cleaned/comparison files")
                                    PlasmaComponents.ToolTip.visible: hovered
                                    onClicked: {
                                        if (historyItem.isExpanded) full.expandedEntryId = -1
                                        full.confirmDeleteId = -1
                                        applet.deleteHistory(historyItem.entryId, true)
                                    }
                                }

                                PlasmaComponents.Button {
                                    flat: true
                                    text: i18n("Cancel")
                                    onClicked: full.confirmDeleteId = -1
                                }
                            }
                        }

                        PlasmaComponents.Label {
                            id: previewLbl
                            visible: !historyItem.isExpanded
                            Layout.fillWidth: true
                            wrapMode: Text.WordWrap
                            maximumLineCount: 4
                            elide: Text.ElideRight
                            text: historyItem.text
                            textFormat: Text.PlainText
                        }

                        PlasmaComponents.Label {
                            textFormat: Text.PlainText
                            visible: !historyItem.isExpanded && previewLbl.truncated
                            Layout.fillWidth: true
                            font.pixelSize: Math.max(9, Kirigami.Theme.smallFont.pixelSize - 1)
                            color: Kirigami.Theme.highlightColor
                            text: i18n("Click to show full text…")
                        }

                        // 1-Click Speaker Rename chips (shown when expanded and transcript has **Speaker:** labels).
                        Flow {
                            visible: historyItem.isExpanded && historyItem.speakers.length > 0
                            Layout.fillWidth: true
                            spacing: 4

                            Repeater {
                                model: historyItem.speakers
                                delegate: PlasmaComponents.Button {
                                    required property string modelData
                                    flat: true
                                    icon.name: "edit-rename"
                                    text: SummaryNav.escapeButtonText(modelData)
                                    PlasmaComponents.ToolTip.text: SummaryNav.escapeRichText(i18n("Rename '%1' in this transcript & saved Markdown", modelData))
                                    PlasmaComponents.ToolTip.visible: hovered
                                    onClicked: {
                                        full.renamingEntryId = historyItem.entryId
                                        full.renamingFrom = modelData
                                        full.renamingTo = modelData
                                        const learnList = historyItem.learnableSpeakers ? historyItem.learnableSpeakers.split("|") : []
                                        full.renamingCanLearn = learnList.indexOf(modelData) >= 0
                                        full.renamingLearnVoice = full.renamingCanLearn
                                    }
                                }
                            }
                        }

                        ColumnLayout {
                            visible: historyItem.isExpanded && full.renamingEntryId === historyItem.entryId
                            Layout.fillWidth: true
                            spacing: 4

                            RowLayout {
                                Layout.fillWidth: true
                                spacing: 4

                                PlasmaComponents.TextField {
                                    Layout.fillWidth: true
                                    placeholderText: i18n("Rename '%1' to…", full.renamingFrom)
                                    text: full.renamingTo
                                    onTextChanged: full.renamingTo = text
                                    onAccepted: full.submitRename()
                                }

                                PlasmaComponents.Button {
                                    text: i18n("Rename")
                                    enabled: full.renamingTo.trim().length > 0 && full.renamingTo.trim() !== full.renamingFrom
                                    onClicked: full.submitRename()
                                }

                                PlasmaComponents.ToolButton {
                                    icon.name: "dialog-cancel-symbolic"
                                    onClicked: {
                                        full.renamingEntryId = -1
                                        full.renamingFrom = ""
                                        full.renamingTo = ""
                                        full.renamingCanLearn = false
                                    }
                                }
                            }

                            PlasmaComponents.CheckBox {
                                visible: full.renamingCanLearn
                                checked: full.renamingLearnVoice
                                text: i18n("Also learn voiceprint (adapts to this room/mic)")
                                onToggled: full.renamingLearnVoice = checked
                            }
                        }

                        TextEdit {
                            id: expandedText
                            visible: historyItem.isExpanded
                            Layout.fillWidth: true
                            readOnly: true
                            selectByMouse: true
                            persistentSelection: true
                            wrapMode: TextEdit.Wrap
                            text: historyItem.text
                            textFormat: TextEdit.PlainText
                            color: Kirigami.Theme.textColor
                            selectionColor: Kirigami.Theme.highlightColor
                            selectedTextColor: Kirigami.Theme.highlightedTextColor
                            font: Kirigami.Theme.defaultFont

                            Keys.onPressed: function(event) {
                                if ((event.modifiers & Qt.ControlModifier) && event.key === Qt.Key_C) {
                                    if (expandedText.selectedText.length > 0) {
                                        applet.copyToClipboard(expandedText.selectedText)
                                        full.copiedEntryId = historyItem.entryId
                                        copiedResetTimer.restart()
                                        event.accepted = true
                                    }
                                }
                            }
                        }

                        // Meeting Attachments toolbar & review panel for saved meetings (supports adding photos post-meeting).
                        Flow {
                            visible: historyItem.isExpanded || historyItem.entryAttachments.length > 0
                            Layout.fillWidth: true
                            spacing: 4

                            PlasmaComponents.Button {
                                flat: true
                                checkable: true
                                checked: full.expandedAttachmentsEntryId === historyItem.entryId
                                icon.name: "mail-attachment-symbolic"
                                text: i18n("Attachments (%1)", historyItem.entryAttachments.length)
                                onClicked: {
                                    full.expandedAttachmentsEntryId =
                                        full.expandedAttachmentsEntryId === historyItem.entryId ? -1 : historyItem.entryId
                                }
                            }

                            PlasmaComponents.ToolButton {
                                visible: historyItem.isExpanded
                                icon.name: "camera-photo-symbolic"
                                PlasmaComponents.ToolTip.text: i18n("Capture screenshot & attach to this meeting")
                                PlasmaComponents.ToolTip.visible: hovered
                                onClicked: applet.captureScreenshot(historyItem.entryId)
                            }

                            PlasmaComponents.ToolButton {
                                visible: historyItem.isExpanded
                                icon.name: "document-open-symbolic"
                                PlasmaComponents.ToolTip.text: i18n("Attach image(s) from disk to this meeting")
                                PlasmaComponents.ToolTip.visible: hovered
                                onClicked: applet.attachImages(historyItem.entryId)
                            }

                            PlasmaComponents.ToolButton {
                                visible: historyItem.isExpanded
                                icon.name: "edit-paste-symbolic"
                                PlasmaComponents.ToolTip.text: i18n("Paste clipboard image into this meeting")
                                PlasmaComponents.ToolTip.visible: hovered
                                onClicked: applet.pasteClipboardImage(historyItem.entryId)
                            }
                        }

                        AttachmentPanel {
                            visible: full.expandedAttachmentsEntryId === historyItem.entryId
                            Layout.fillWidth: true
                            applet: full.applet
                            entryId: historyItem.entryId
                            attachmentsDir: historyItem.entryAttachmentsDir
                            attachments: historyItem.entryAttachments
                            allowAnalyze: true
                        }

                        // Live AI Cleanup / Vision Analysis progress indicator for this meeting.
                        ColumnLayout {
                            visible: applet.aiCleaningId === historyItem.entryId
                            Layout.fillWidth: true
                            spacing: 2

                            PlasmaComponents.Label {
                                textFormat: Text.PlainText
                                Layout.fillWidth: true
                                font.pixelSize: Kirigami.Theme.smallFont.pixelSize
                                color: Kirigami.Theme.highlightColor
                                text: applet.aiProgressMessage.length > 0
                                    ? applet.aiProgressMessage
                                    : i18n("Running local AI cleanup…")
                            }

                            PlasmaComponents.ProgressBar {
                                Layout.fillWidth: true
                                indeterminate: applet.aiProgressTotal <= 0
                                from: 0
                                to: Math.max(1, applet.aiProgressTotal)
                                value: applet.aiProgressCurrent
                            }
                        }

                        // Outdated summary notice when attachments were added, edited, toggled, or removed after summary.
                        Kirigami.InlineMessage {
                            visible: historyItem.summaryOutdated
                            Layout.fillWidth: true
                            type: Kirigami.MessageType.Warning
                            text: i18n("Attachments changed since this summary was generated.")
                            actions: [
                                Kirigami.Action {
                                    text: i18n("Regenerate")
                                    icon.name: "view-refresh-symbolic"
                                    enabled: applet.aiCleaningId < 0
                                    onTriggered: applet.cleanWithAi(historyItem.entryId)
                                }
                            ]
                        }

                        // Interactive AI Cleanup / Multi-Model Comparison Review panel (preserves original above).
                        Rectangle {
                            visible: historyItem.selectedAiVariant !== null
                            Layout.fillWidth: true
                            radius: 5
                            color: Qt.rgba(Kirigami.Theme.positiveTextColor.r, Kirigami.Theme.positiveTextColor.g, Kirigami.Theme.positiveTextColor.b, 0.08)
                            border.width: 1
                            border.color: Qt.rgba(Kirigami.Theme.positiveTextColor.r, Kirigami.Theme.positiveTextColor.g, Kirigami.Theme.positiveTextColor.b, 0.30)
                            implicitHeight: aiReviewCol.implicitHeight + Kirigami.Units.smallSpacing * 2

                            ColumnLayout {
                                id: aiReviewCol
                                anchors.fill: parent
                                anchors.margins: Kirigami.Units.smallSpacing
                                spacing: 6

                                RowLayout {
                                    Layout.fillWidth: true
                                    spacing: 4

                                    PlasmaComponents.Label {
                                        textFormat: Text.PlainText
                                        text: {
                                            if (historyItem.aiVariants.length > 1) {
                                                return i18n("AI Comparison (%1 models)", historyItem.aiVariants.length)
                                            }
                                            const sel = historyItem.selectedAiVariant
                                            const lbl = sel ? applet.shortModelLabel(sel.label) : ""
                                            const dur = (sel && sel.duration_secs !== null && sel.duration_secs !== undefined)
                                                ? (" · " + Number(sel.duration_secs).toFixed(1) + "s")
                                                : ""
                                            if (historyItem.aiIsComparison) {
                                                return i18n("AI Comparison (1 ok · %1%2)", lbl, dur)
                                            }
                                            return i18n("AI Cleaned (%1%2)", lbl, dur)
                                        }
                                        font.pixelSize: Kirigami.Theme.smallFont.pixelSize
                                        font.bold: true
                                        color: Kirigami.Theme.positiveTextColor
                                        Layout.fillWidth: true
                                    }

                                    // Separate local vision processing time badge (never mixed into text-model timings).
                                    Rectangle {
                                        visible: historyItem.aiResult
                                            && historyItem.aiResult.visionDurationSecs !== null
                                            && historyItem.aiResult.visionDurationSecs !== undefined
                                            && historyItem.aiResult.visionDurationSecs > 0
                                        radius: 4
                                        color: Qt.rgba(Kirigami.Theme.highlightColor.r, Kirigami.Theme.highlightColor.g, Kirigami.Theme.highlightColor.b, 0.16)
                                        implicitWidth: visTimeLbl.implicitWidth + 10
                                        implicitHeight: visTimeLbl.implicitHeight + 4

                                        PlasmaComponents.Label {
                                            id: visTimeLbl
                                            textFormat: Text.PlainText
                                            anchors.centerIn: parent
                                            font.pixelSize: Math.max(9, Kirigami.Theme.smallFont.pixelSize - 1)
                                            font.bold: true
                                            color: Kirigami.Theme.highlightColor
                                            text: historyItem.aiResult && historyItem.aiResult.visionDurationSecs
                                                ? i18n("Vision: %1s", Number(historyItem.aiResult.visionDurationSecs).toFixed(1))
                                                : ""
                                        }
                                    }

                                    PlasmaComponents.ToolButton {
                                        icon.name: "window-close-symbolic"
                                        PlasmaComponents.ToolTip.text: i18n("Hide review (saved file stays in archive)")
                                        PlasmaComponents.ToolTip.visible: hovered
                                        onClicked: applet.dismissAiResult(historyItem.entryId)
                                    }
                                }

                                // Separate partial-failure warning banner (never mixed into selectable model tabs).
                                Kirigami.InlineMessage {
                                    visible: historyItem.aiWarnings.length > 0
                                    Layout.fillWidth: true
                                    type: Kirigami.MessageType.Warning
                                    text: SummaryNav.escapeRichText(historyItem.aiWarnings.join("\n"))
                                }

                                // Model switcher tabs when comparing multiple cleaned versions (wraps cleanly for 4–5 models).
                                Flow {
                                    visible: historyItem.aiVariants.length > 1
                                    Layout.fillWidth: true
                                    spacing: 4

                                    Repeater {
                                        model: historyItem.aiVariants
                                        delegate: PlasmaComponents.Button {
                                            required property int index
                                            required property var modelData
                                            checkable: true
                                            checked: index === historyItem.aiSelectedIdx
                                            text: SummaryNav.escapeButtonText(
                                                applet.shortModelLabel(modelData.label)
                                                + (modelData.duration_secs !== null && modelData.duration_secs !== undefined
                                                    ? " (" + Number(modelData.duration_secs).toFixed(1) + "s)"
                                                    : "")
                                            )
                                            PlasmaComponents.ToolTip.text: SummaryNav.escapeRichText(modelData.label)
                                            PlasmaComponents.ToolTip.visible: hovered
                                            onClicked: {
                                                applet.selectAiVariant(historyItem.entryId, index)
                                                aiVariantText.deselect()
                                                const flick = aiScrollView.contentItem
                                                if (flick && flick.contentY !== undefined) {
                                                    flick.contentY = 0
                                                }
                                            }
                                        }
                                    }
                                }

                                // Quick navigation for the currently selected summary variant:
                                // "Review questions" jumps to a safe nonempty ## Open Questions list section;
                                // verified attachment citations open the meeting's stored original attachment.
                                Flow {
                                    visible: historyItem.selectedAiOpenQuestions !== null || historyItem.selectedAiCitedAttachments.length > 0
                                    Layout.fillWidth: true
                                    spacing: 4

                                    PlasmaComponents.Button {
                                        visible: historyItem.selectedAiOpenQuestions !== null
                                        flat: true
                                        icon.name: "dialog-question-symbolic"
                                        text: i18n("Review questions")
                                        PlasmaComponents.ToolTip.text: historyItem.selectedAiOpenQuestions
                                            ? i18n("Jump to Open Questions (%1)", historyItem.selectedAiOpenQuestions.itemCount)
                                            : ""
                                        PlasmaComponents.ToolTip.visible: hovered
                                        onClicked: {
                                            const target = historyItem.selectedAiOpenQuestions
                                            if (!target) return
                                            aiVariantText.cursorPosition = target.charStart
                                            aiVariantText.select(target.charStart, target.lineEnd)
                                            const rect = aiVariantText.positionToRectangle(target.charStart)
                                            const flick = aiScrollView.contentItem
                                            if (flick && flick.contentHeight !== undefined && flick.height !== undefined) {
                                                const maxY = Math.max(0, flick.contentHeight - flick.height)
                                                flick.contentY = Math.max(0, Math.min(maxY, rect.y - 6))
                                            }
                                        }
                                    }

                                    Repeater {
                                        model: historyItem.selectedAiCitedAttachments
                                        delegate: PlasmaComponents.Button {
                                            required property var modelData
                                            flat: true
                                            icon.name: "mail-attachment-symbolic"
                                            text: SummaryNav.escapeButtonText(
                                                modelData.shortTitle
                                                    ? i18n("Attachment %1 [%2] · %3", modelData.index, modelData.timestampMmSs, modelData.shortTitle)
                                                    : i18n("Attachment %1 [%2]", modelData.index, modelData.timestampMmSs)
                                            )
                                            PlasmaComponents.ToolTip.text: SummaryNav.escapeRichText(
                                                modelData.title
                                                    ? i18n("Open original Attachment %1 [%2]: %3", modelData.index, modelData.timestampMmSs, modelData.title)
                                                    : i18n("Open original Attachment %1 [%2]", modelData.index, modelData.timestampMmSs)
                                            )
                                            PlasmaComponents.ToolTip.visible: hovered
                                            onClicked: {
                                                if (modelData.fileUrl) {
                                                    Qt.openUrlExternally(modelData.fileUrl)
                                                }
                                            }
                                        }
                                    }
                                }

                                PlasmaComponents.ScrollView {
                                    id: aiScrollView
                                    Layout.fillWidth: true
                                    Layout.preferredHeight: Math.min(Math.max(aiVariantText.contentHeight + 10, Kirigami.Units.gridUnit * 3), Kirigami.Units.gridUnit * 13)
                                    Layout.maximumHeight: Kirigami.Units.gridUnit * 13
                                    clip: true

                                    TextEdit {
                                        id: aiVariantText
                                        width: aiScrollView.availableWidth
                                        readOnly: true
                                        selectByMouse: true
                                        persistentSelection: true
                                        wrapMode: TextEdit.Wrap
                                        text: historyItem.selectedAiVariant ? historyItem.selectedAiVariant.text : ""
                                        textFormat: TextEdit.PlainText
                                        color: Kirigami.Theme.textColor
                                        selectionColor: Kirigami.Theme.highlightColor
                                        selectedTextColor: Kirigami.Theme.highlightedTextColor
                                        font: Kirigami.Theme.defaultFont

                                        Keys.onPressed: function(event) {
                                            if ((event.modifiers & Qt.ControlModifier) && event.key === Qt.Key_C) {
                                                if (aiVariantText.selectedText.length > 0) {
                                                    applet.copyToClipboard(aiVariantText.selectedText)
                                                    event.accepted = true
                                                }
                                            }
                                        }
                                    }
                                }

                                Flow {
                                    Layout.fillWidth: true
                                    spacing: 4

                                    PlasmaComponents.Button {
                                        icon.name: "edit-copy-symbolic"
                                        text: i18n("Copy")
                                        PlasmaComponents.ToolTip.text: i18n("Copy this cleaned version to clipboard")
                                        PlasmaComponents.ToolTip.visible: hovered
                                        onClicked: {
                                            if (historyItem.selectedAiVariant) {
                                                applet.copyToClipboard(historyItem.selectedAiVariant.text)
                                            }
                                        }
                                    }

                                    PlasmaComponents.Button {
                                        icon.name: "document-save-symbolic"
                                        text: i18n("Save .md")
                                        PlasmaComponents.ToolTip.text: i18n("Save this preferred version as its own Markdown file (never overwrites original or comparisons)")
                                        PlasmaComponents.ToolTip.visible: hovered
                                        onClicked: {
                                            if (historyItem.selectedAiVariant) {
                                                applet.saveAiResult(
                                                    historyItem.entryId,
                                                    historyItem.selectedAiVariant.label,
                                                    historyItem.selectedAiVariant.text,
                                                    true
                                                )
                                            }
                                        }
                                    }

                                    PlasmaComponents.Button {
                                        visible: historyItem.aiIsComparison
                                            && historyItem.selectedAiVariant !== null
                                            && applet.modelPresetForLabel(historyItem.selectedAiVariant.label).length > 0
                                        flat: true
                                        icon.name: "favorite-symbolic"
                                        text: historyItem.selectedAiVariant
                                            ? SummaryNav.escapeButtonText(i18n("Default to %1", applet.shortModelLabel(historyItem.selectedAiVariant.label)))
                                            : ""
                                        PlasmaComponents.ToolTip.text: i18n("Switch AI Cleanup from Compare mode to this model")
                                        PlasmaComponents.ToolTip.visible: hovered
                                        onClicked: {
                                            if (historyItem.selectedAiVariant) {
                                                const preset = applet.modelPresetForLabel(historyItem.selectedAiVariant.label)
                                                if (preset) {
                                                    applet.updateSettings({ ai_cleanup_command: applet.aiHelperCommand(preset) })
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // Quick Output Preset switcher (Paste Ctrl+V | Terminal Ctrl+Shift+V | Copy Only).
        RowLayout {
            visible: !full.showSettings && !full.isOffline
            Layout.fillWidth: true
            spacing: 4

            PlasmaComponents.Button {
                Layout.fillWidth: true
                checkable: true
                checked: applet.outputPreset === "paste"
                text: i18n("Paste")
                PlasmaComponents.ToolTip.text: i18n("Copy + Ctrl+V (GUI apps & Ghostty)")
                PlasmaComponents.ToolTip.visible: hovered
                onClicked: applet.setOutputPreset("paste")
            }

            PlasmaComponents.Button {
                Layout.fillWidth: true
                checkable: true
                checked: applet.outputPreset === "paste_terminal"
                text: i18n("Terminal")
                PlasmaComponents.ToolTip.text: i18n("Copy + Ctrl+Shift+V (Konsole, etc.)")
                PlasmaComponents.ToolTip.visible: hovered
                onClicked: applet.setOutputPreset("paste_terminal")
            }

            PlasmaComponents.Button {
                Layout.fillWidth: true
                checkable: true
                checked: applet.outputPreset === "clipboard"
                text: i18n("Copy Only")
                PlasmaComponents.ToolTip.text: i18n("Copy to clipboard without auto-pasting")
                PlasmaComponents.ToolTip.visible: hovered
                onClicked: applet.setOutputPreset("clipboard")
            }
        }
    }
}
