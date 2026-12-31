import QtQuick
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.kde.plasma.components as PlasmaComponents
import "AiPresets.js" as AiPresets
import "SummaryNav.js" as SummaryNav

// Unified in-widget Settings screen: every feature can be toggled on/off live without editing config.toml.
PlasmaComponents.ScrollView {
    id: settingsView
    required property var applet

    property string newVocabText: ""
    property string newVoiceName: ""
    property string promptDraft: ""
    property bool promptDirty: false

    Connections {
        target: settingsView.applet
        function onSettingsChanged() {
            if (!settingsView.promptDirty) {
                settingsView.promptDraft = settingsView.applet.settings.ai_prompt_template || ""
            }
        }
    }

    Component.onCompleted: {
        promptDraft = applet.settings.ai_prompt_template || ""
    }

    function addVocabPhrase() {
        const trimmed = newVocabText.trim()
        if (!trimmed) return
        const current = (applet.settings.context_phrases || []).slice()
        if (!current.some(p => p.toLowerCase() === trimmed.toLowerCase())) {
            current.push(trimmed)
            applet.setVocabulary(current)
        }
        newVocabText = ""
    }

    function removeVocabPhrase(phrase) {
        const next = (applet.settings.context_phrases || []).filter(p => p !== phrase)
        applet.setVocabulary(next)
    }

    contentWidth: availableWidth

    ColumnLayout {
        width: settingsView.availableWidth
        spacing: Kirigami.Units.mediumSpacing

        // --- Section: Meeting Mode, Audio Source & Speaker Diarization ---
        PlasmaComponents.Label {
            textFormat: Text.PlainText
            text: i18n("Meeting Mode & Speakers")
            font.bold: true
            font.pixelSize: Kirigami.Theme.smallFont.pixelSize
            opacity: 0.75
        }

        Rectangle {
            Layout.fillWidth: true
            radius: 6
            color: Qt.rgba(Kirigami.Theme.textColor.r, Kirigami.Theme.textColor.g, Kirigami.Theme.textColor.b, 0.05)
            implicitHeight: spkCol.implicitHeight + Kirigami.Units.mediumSpacing * 2

            ColumnLayout {
                id: spkCol
                anchors.fill: parent
                anchors.margins: Kirigami.Units.mediumSpacing
                spacing: Kirigami.Units.smallSpacing

                PlasmaComponents.Switch {
                    Layout.fillWidth: true
                    text: i18n("Meeting Mode (no time limit, saved without pasting)")
                    checked: !!applet.settings.meeting_mode
                    onToggled: applet.updateSettings({ meeting_mode: checked })
                }

                PlasmaComponents.Label {
                    textFormat: Text.PlainText
                    text: i18n("Audio Source")
                    font.pixelSize: Kirigami.Theme.smallFont.pixelSize
                    opacity: 0.75
                }

                RowLayout {
                    Layout.fillWidth: true
                    spacing: 4

                    PlasmaComponents.Button {
                        Layout.fillWidth: true
                        checkable: true
                        checked: (applet.settings.audio_source || "mic") === "mic"
                        text: i18n("Mic")
                        onClicked: applet.updateSettings({ audio_source: "mic" })
                    }

                    PlasmaComponents.Button {
                        Layout.fillWidth: true
                        checkable: true
                        checked: applet.settings.audio_source === "mic_and_system"
                        text: i18n("Mic + System")
                        PlasmaComponents.ToolTip.text: i18n("Online calls: labels Mic as 'You' and captures system audio separately")
                        PlasmaComponents.ToolTip.visible: hovered
                        onClicked: applet.updateSettings({ audio_source: "mic_and_system" })
                    }

                    PlasmaComponents.Button {
                        Layout.fillWidth: true
                        checkable: true
                        checked: applet.settings.audio_source === "system"
                        text: i18n("System")
                        PlasmaComponents.ToolTip.text: i18n("Capture desktop/call output monitor only")
                        PlasmaComponents.ToolTip.visible: hovered
                        onClicked: applet.updateSettings({ audio_source: "system" })
                    }
                }

                PlasmaComponents.Switch {
                    Layout.fillWidth: true
                    text: i18n("Identify speakers")
                    checked: !!applet.settings.diarization_enabled
                    onToggled: applet.updateSettings({ diarization_enabled: checked })
                }

                PlasmaComponents.Label {
                    textFormat: Text.PlainText
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    font.pixelSize: Math.max(9, Kirigami.Theme.smallFont.pixelSize - 1)
                    opacity: 0.65
                    text: applet.settings.speaker_model_loaded
                        ? i18n("WeSpeaker ResNet34-LM loaded in RAM (works across all languages).")
                        : applet.settings.speaker_model_downloaded
                            ? i18n("WeSpeaker ResNet34-LM ready on disk (0 MB RAM while off).")
                            : i18n("Will download WeSpeaker ResNet34-LM (~25 MiB) when enabled.")
                }

                RowLayout {
                    Layout.fillWidth: true
                    visible: !!applet.settings.diarization_enabled
                    spacing: 8

                    PlasmaComponents.Label {
                        textFormat: Text.PlainText
                        text: i18n("Split sensitivity")
                        font.pixelSize: Kirigami.Theme.smallFont.pixelSize
                        opacity: 0.75
                    }

                    PlasmaComponents.Slider {
                        Layout.fillWidth: true
                        from: 0.32
                        to: 0.68
                        stepSize: 0.02
                        value: applet.settings.speaker_threshold !== undefined ? applet.settings.speaker_threshold : 0.48
                        onMoved: applet.updateSettings({ speaker_threshold: value })
                    }
                }

                // Named Voiceprints (5-second enrollment)
                PlasmaComponents.Label {
                    textFormat: Text.PlainText
                    text: i18n("Named Voiceprints (5s enrollment)")
                    font.pixelSize: Kirigami.Theme.smallFont.pixelSize
                    opacity: 0.75
                }

                RowLayout {
                    Layout.fillWidth: true
                    spacing: 4

                    PlasmaComponents.TextField {
                        Layout.fillWidth: true
                        enabled: !applet.enrollingVoice && applet.dictationState === "idle"
                        placeholderText: i18n("Speaker name (e.g. Alice)…")
                        text: settingsView.newVoiceName
                        onTextChanged: settingsView.newVoiceName = text
                        onAccepted: {
                            if (settingsView.newVoiceName.trim().length > 0 && !applet.enrollingVoice && applet.dictationState === "idle") {
                                applet.enrollVoice(settingsView.newVoiceName)
                                settingsView.newVoiceName = ""
                            }
                        }
                    }

                    PlasmaComponents.Button {
                        icon.name: "audio-input-microphone-symbolic"
                        text: applet.enrollingVoice ? i18n("Listening…") : i18n("Enroll (5s)")
                        enabled: settingsView.newVoiceName.trim().length > 0 && !applet.enrollingVoice && applet.dictationState === "idle"
                        PlasmaComponents.ToolTip.text: i18n("Speak normally for 5 seconds to save a named voiceprint")
                        PlasmaComponents.ToolTip.visible: hovered
                        onClicked: {
                            applet.enrollVoice(settingsView.newVoiceName)
                            settingsView.newVoiceName = ""
                        }
                    }
                }

                ColumnLayout {
                    visible: applet.enrollingVoice
                    Layout.fillWidth: true
                    spacing: 2

                    PlasmaComponents.Label {
                        textFormat: Text.PlainText
                        Layout.fillWidth: true
                        font.pixelSize: Kirigami.Theme.smallFont.pixelSize
                        color: Kirigami.Theme.highlightColor
                        text: i18n("Speak naturally for '%1'… (%2s / 5.0s)", applet.enrollingVoiceName, applet.enrollProgressSecs.toFixed(1))
                    }

                    PlasmaComponents.ProgressBar {
                        Layout.fillWidth: true
                        from: 0.0
                        to: 5.0
                        value: Math.min(5.0, applet.enrollProgressSecs)
                    }
                }

                Flow {
                    Layout.fillWidth: true
                    spacing: 4
                    visible: (applet.settings.enrolled_voices || []).length > 0

                    Repeater {
                        model: applet.settings.enrolled_voices || []
                        delegate: Rectangle {
                            required property var modelData
                            radius: 4
                            color: Qt.rgba(Kirigami.Theme.positiveTextColor.r, Kirigami.Theme.positiveTextColor.g, Kirigami.Theme.positiveTextColor.b, 0.16)
                            implicitWidth: voiceChipRow.implicitWidth + 10
                            implicitHeight: voiceChipRow.implicitHeight + 4

                            RowLayout {
                                id: voiceChipRow
                                anchors.centerIn: parent
                                spacing: 4

                                PlasmaComponents.Label {
                                    textFormat: Text.PlainText
                                    text: modelData.name
                                    font.pixelSize: Kirigami.Theme.smallFont.pixelSize

                                    MouseArea {
                                        anchors.fill: parent
                                        hoverEnabled: true
                                        PlasmaComponents.ToolTip.text: {
                                            const p = modelData.prototypes_count || 1
                                            const s = modelData.samples_count || 1
                                            return SummaryNav.escapeRichText(
                                                i18n("%1: %2 voice variant(s) learned from %3 sample(s)", modelData.name, p, s)
                                            )
                                        }
                                        PlasmaComponents.ToolTip.visible: containsMouse
                                    }
                                }

                                PlasmaComponents.ToolButton {
                                    Layout.preferredWidth: 16
                                    Layout.preferredHeight: 16
                                    padding: 0
                                    icon.name: (applet.settings.owner_voice || "").toLowerCase() === modelData.name.toLowerCase()
                                        ? "starred-symbolic"
                                        : "non-starred-symbolic"
                                    PlasmaComponents.ToolTip.text: (applet.settings.owner_voice || "").toLowerCase() === modelData.name.toLowerCase()
                                        ? i18n("Device owner voiceprint (click to clear)")
                                        : SummaryNav.escapeRichText(i18n("Set '%1' as device owner voiceprint", modelData.name))
                                    PlasmaComponents.ToolTip.visible: hovered
                                    onClicked: {
                                        const isOwner = (applet.settings.owner_voice || "").toLowerCase() === modelData.name.toLowerCase()
                                        applet.updateSettings({ owner_voice: isOwner ? "" : modelData.name })
                                    }
                                }

                                PlasmaComponents.ToolButton {
                                    Layout.preferredWidth: 16
                                    Layout.preferredHeight: 16
                                    padding: 0
                                    icon.name: "window-close-symbolic"
                                    PlasmaComponents.ToolTip.text: SummaryNav.escapeRichText(i18n("Delete voiceprint '%1'", modelData.name))
                                    PlasmaComponents.ToolTip.visible: hovered
                                    onClicked: applet.deleteVoice(modelData.name)
                                }
                            }
                        }
                    }
                }

                PlasmaComponents.Switch {
                    visible: (applet.settings.enrolled_voices || []).length > 0
                    enabled: !!(applet.settings.owner_voice && applet.settings.owner_voice.length > 0)
                    Layout.fillWidth: true
                    text: applet.settings.owner_voice
                        ? i18n("Auto-adapt '%1' from solo mic dictations", applet.settings.owner_voice)
                        : i18n("Star a voiceprint above to enable auto-adaptation")
                    checked: !!applet.settings.auto_adapt_owner
                    onToggled: applet.updateSettings({ auto_adapt_owner: checked })
                }
            }
        }

        // --- Section: AI Cleanup ---
        PlasmaComponents.Label {
            textFormat: Text.PlainText
            text: i18n("AI Cleanup")
            font.bold: true
            font.pixelSize: Kirigami.Theme.smallFont.pixelSize
            opacity: 0.75
        }

        Rectangle {
            Layout.fillWidth: true
            radius: 6
            color: Qt.rgba(Kirigami.Theme.textColor.r, Kirigami.Theme.textColor.g, Kirigami.Theme.textColor.b, 0.05)
            implicitHeight: aiCol.implicitHeight + Kirigami.Units.mediumSpacing * 2

            ColumnLayout {
                id: aiCol
                anchors.fill: parent
                anchors.margins: Kirigami.Units.mediumSpacing
                spacing: Kirigami.Units.smallSpacing

                PlasmaComponents.Label {
                    textFormat: Text.PlainText
                    visible: !!applet.settings.ai_helper_path
                    text: i18n("Local AI Presets")
                    font.pixelSize: Kirigami.Theme.smallFont.pixelSize
                    opacity: 0.75
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                }

                // Helper presets only appear when `tiny-dictate-cleanup` is installed locally;
                // users without a local AI helper see a clean Prompt Only + optional custom command setup.
                Flow {
                    visible: !!applet.settings.ai_helper_path
                    Layout.fillWidth: true
                    spacing: 4

                    PlasmaComponents.Button {
                        id: quickCompareBtn
                        checkable: true
                        checked: AiPresets.isQuickComparePreset(applet.currentAiPreset())
                        text: applet.currentAiPreset() === "compare_quick_poro3"
                            ? i18n("Quick Compare (3)")
                            : i18n("Quick Compare")
                        PlasmaComponents.ToolTip.text: i18n("Fast comparison of Gemma E4B and Gemma 12B (plus optional Poro 3 35B)")
                        PlasmaComponents.ToolTip.visible: hovered
                        onClicked: {
                            if (!AiPresets.isQuickComparePreset(applet.currentAiPreset())) {
                                applet.updateSettings({ ai_cleanup_command: applet.aiHelperCommand("compare_quick") })
                            }
                            quickCompareBtn.checked = Qt.binding(function() {
                                return AiPresets.isQuickComparePreset(applet.currentAiPreset())
                            })
                        }
                    }

                    PlasmaComponents.Button {
                        id: compareAllBtn
                        checkable: true
                        checked: AiPresets.isStandardComparePreset(applet.currentAiPreset())
                        text: applet.currentAiPreset() === "compare5" ? i18n("Compare All (5)") : i18n("Compare All")
                        PlasmaComponents.ToolTip.text: i18n("Run local models sequentially (Gemma E4B, Qwen 9B, Poro 2 8B, Gemma 12B — plus optional Poro 3 35B) to compare quality and speed")
                        PlasmaComponents.ToolTip.visible: hovered
                        onClicked: {
                            if (!AiPresets.isStandardComparePreset(applet.currentAiPreset())) {
                                applet.updateSettings({ ai_cleanup_command: applet.aiHelperCommand("compare") })
                            }
                            compareAllBtn.checked = Qt.binding(function() {
                                return AiPresets.isStandardComparePreset(applet.currentAiPreset())
                            })
                        }
                    }

                    PlasmaComponents.Button {
                        checkable: true
                        checked: applet.currentAiPreset() === "gemma"
                        text: i18n("Gemma E4B")
                        PlasmaComponents.ToolTip.text: i18n("Default fast cleanup with gemma-4-E4B-it-Q4_K_M")
                        PlasmaComponents.ToolTip.visible: hovered
                        onClicked: applet.updateSettings({ ai_cleanup_command: applet.aiHelperCommand("gemma") })
                    }

                    PlasmaComponents.Button {
                        checkable: true
                        checked: applet.currentAiPreset() === "gemma12"
                        text: i18n("Gemma 12B")
                        PlasmaComponents.ToolTip.text: i18n("Higher-capacity cleanup with gemma-4-12b-it-Q5_K_M")
                        PlasmaComponents.ToolTip.visible: hovered
                        onClicked: applet.updateSettings({ ai_cleanup_command: applet.aiHelperCommand("gemma12") })
                    }

                    PlasmaComponents.Button {
                        checkable: true
                        checked: applet.currentAiPreset() === "poro"
                        text: i18n("Poro 2 8B")
                        PlasmaComponents.ToolTip.text: i18n("Finnish-focused cleanup with Llama-Poro-2-8B-Instruct.i1-Q6_K")
                        PlasmaComponents.ToolTip.visible: hovered
                        onClicked: applet.updateSettings({ ai_cleanup_command: applet.aiHelperCommand("poro") })
                    }

                    PlasmaComponents.Button {
                        checkable: true
                        checked: applet.currentAiPreset() === "poro3"
                        text: i18n("Poro 3 35B")
                        PlasmaComponents.ToolTip.text: i18n("Optional Finnish-focused MoE cleanup with Poro-3-35B-A3B.i1-Q4_K_M (slower)")
                        PlasmaComponents.ToolTip.visible: hovered
                        onClicked: applet.updateSettings({ ai_cleanup_command: applet.aiHelperCommand("poro3") })
                    }

                    PlasmaComponents.Button {
                        checkable: true
                        checked: applet.currentAiPreset() === "qwen"
                        text: i18n("Qwen 9B")
                        PlasmaComponents.ToolTip.text: i18n("Local cleanup with Qwen3.5-9B-Q8_0")
                        PlasmaComponents.ToolTip.visible: hovered
                        onClicked: applet.updateSettings({ ai_cleanup_command: applet.aiHelperCommand("qwen") })
                    }

                    PlasmaComponents.Button {
                        checkable: true
                        checked: applet.currentAiPreset() === "off"
                        text: i18n("Prompt Only")
                        PlasmaComponents.ToolTip.text: i18n("Disable CLI runner; use 1-click Copy AI Prompt")
                        PlasmaComponents.ToolTip.visible: hovered
                        onClicked: applet.updateSettings({ ai_cleanup_command: "" })
                    }
                }

                PlasmaComponents.CheckBox {
                    visible: !!applet.settings.ai_helper_path
                        && AiPresets.isComparePreset(applet.currentAiPreset())
                    Layout.fillWidth: true
                    checked: AiPresets.isPoro3IncludedInCompare(applet.currentAiPreset())
                    text: AiPresets.isQuickComparePreset(applet.currentAiPreset())
                        ? i18n("Include Poro 3 35B in Quick Compare (3 models, slower)")
                        : i18n("Include Poro 3 35B in Compare All (5 models, slower)")
                    PlasmaComponents.ToolTip.text: AiPresets.isQuickComparePreset(applet.currentAiPreset())
                        ? i18n("Adds --include-poro3 to run Gemma E4B, Gemma 12B, and Poro 3 35B sequentially")
                        : i18n("Adds --include-poro3 to run Poro-3-35B-A3B.i1-Q4_K_M alongside the standard four comparison models")
                    PlasmaComponents.ToolTip.visible: hovered
                    onToggled: applet.toggleComparePoro3(checked)
                }

                PlasmaComponents.Switch {
                    Layout.fillWidth: true
                    text: i18n("Auto-analyze attachments during recording (%1)", applet.settings.vision_model || "Qwen3-VL-8B-Vision")
                    checked: !!applet.settings.auto_analyze_live
                    PlasmaComponents.ToolTip.text: i18n("Off by default: analyzing attachments sequentially after Stop avoids switching GPU models while recording.")
                    PlasmaComponents.ToolTip.visible: hovered
                    onToggled: applet.updateSettings({ auto_analyze_live: checked })
                }

                PlasmaComponents.Label {
                    textFormat: Text.PlainText
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    font.pixelSize: Math.max(9, Kirigami.Theme.smallFont.pixelSize - 1)
                    color: applet.currentAiPreset() === "custom"
                        ? Kirigami.Theme.highlightColor
                        : applet.settings.ai_helper_path
                            ? Kirigami.Theme.positiveTextColor
                            : Kirigami.Theme.textColor
                    opacity: 0.78
                    text: applet.currentAiPreset() === "custom"
                        ? i18n("Custom shell command active. Pick any preset above or edit below.")
                        : applet.settings.ai_helper_path
                            ? i18n("Local AI helper detected (%1). Or enter any custom command below.", applet.settings.ai_helper_path)
                            : i18n("Optional shell command reading prompt on stdin and writing Markdown to stdout (preserves originals, never overwrites previous comparisons).")
                }

                PlasmaComponents.TextField {
                    Layout.fillWidth: true
                    placeholderText: i18n("Custom command (e.g. tiny-dictate-cleanup --compare)")
                    text: applet.settings.ai_cleanup_command || ""
                    onEditingFinished: {
                        if (text.trim() !== (applet.settings.ai_cleanup_command || "")) {
                            applet.updateSettings({ ai_cleanup_command: text.trim() })
                        }
                    }
                }

                PlasmaComponents.Label {
                    textFormat: Text.PlainText
                    text: i18n("Cleanup Prompt Template (use {transcript} placeholder)")
                    font.pixelSize: Kirigami.Theme.smallFont.pixelSize
                    opacity: 0.75
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                }

                PlasmaComponents.ScrollView {
                    Layout.fillWidth: true
                    Layout.preferredHeight: Kirigami.Units.gridUnit * 5

                    PlasmaComponents.TextArea {
                        wrapMode: TextEdit.Wrap
                        font.pixelSize: Kirigami.Theme.smallFont.pixelSize
                        text: settingsView.promptDirty
                            ? settingsView.promptDraft
                            : (applet.settings.ai_prompt_template || "")
                        onTextChanged: {
                            if (activeFocus) {
                                settingsView.promptDraft = text
                                settingsView.promptDirty = true
                            }
                        }
                    }
                }

                RowLayout {
                    Layout.fillWidth: true
                    spacing: 4

                    PlasmaComponents.Button {
                        flat: true
                        text: i18n("Reset Default")
                        PlasmaComponents.ToolTip.text: i18n("Restore default prompt (enables chunking, summary & marker checks)")
                        PlasmaComponents.ToolTip.visible: hovered
                        onClicked: {
                            applet.updateSettings({ ai_prompt_template: "" })
                            settingsView.promptDirty = false
                        }
                    }

                    Item { Layout.fillWidth: true }

                    PlasmaComponents.Button {
                        visible: settingsView.promptDirty
                        text: i18n("Discard")
                        onClicked: {
                            settingsView.promptDirty = false
                            settingsView.promptDraft = applet.settings.ai_prompt_template || ""
                        }
                    }

                    PlasmaComponents.Button {
                        visible: settingsView.promptDirty
                        highlighted: true
                        text: i18n("Save Prompt")
                        onClicked: {
                            applet.updateSettings({ ai_prompt_template: settingsView.promptDraft })
                            settingsView.promptDirty = false
                        }
                    }
                }
            }
        }

        // --- Section: Autosave Archive & History ---
        PlasmaComponents.Label {
            textFormat: Text.PlainText
            text: i18n("Autosave Archive & History")
            font.bold: true
            font.pixelSize: Kirigami.Theme.smallFont.pixelSize
            opacity: 0.75
        }

        Rectangle {
            Layout.fillWidth: true
            radius: 6
            color: Qt.rgba(Kirigami.Theme.textColor.r, Kirigami.Theme.textColor.g, Kirigami.Theme.textColor.b, 0.05)
            implicitHeight: archiveCol.implicitHeight + Kirigami.Units.mediumSpacing * 2

            ColumnLayout {
                id: archiveCol
                anchors.fill: parent
                anchors.margins: Kirigami.Units.mediumSpacing
                spacing: Kirigami.Units.smallSpacing

                PlasmaComponents.Switch {
                    Layout.fillWidth: true
                    text: i18n("Autosave dictations as Markdown")
                    checked: !!applet.settings.archive_enabled
                    onToggled: applet.updateSettings({ archive_enabled: checked })
                }

                RowLayout {
                    Layout.fillWidth: true
                    enabled: !!applet.settings.archive_enabled
                    spacing: 4

                    PlasmaComponents.Button {
                        Layout.fillWidth: true
                        checkable: true
                        checked: (applet.settings.archive_layout || "daily") === "daily"
                        text: i18n("Daily (.md)")
                        onClicked: applet.updateSettings({ archive_layout: "daily" })
                    }

                    PlasmaComponents.Button {
                        Layout.fillWidth: true
                        checkable: true
                        checked: applet.settings.archive_layout === "per_entry"
                        text: i18n("Per-entry (.md)")
                        onClicked: applet.updateSettings({ archive_layout: "per_entry" })
                    }
                }

                RowLayout {
                    Layout.fillWidth: true
                    enabled: !!applet.settings.archive_enabled
                    spacing: 4

                    PlasmaComponents.TextField {
                        id: archiveDirField
                        Layout.fillWidth: true
                        placeholderText: i18n("Archive folder path…")
                        text: applet.settings.archive_dir || ""
                        onEditingFinished: {
                            if (text.trim() !== (applet.settings.archive_dir || "")) {
                                applet.updateSettings({ archive_dir: text.trim() })
                            }
                        }
                    }

                    PlasmaComponents.ToolButton {
                        icon.name: "folder-open-symbolic"
                        PlasmaComponents.ToolTip.text: i18n("Open archive folder")
                        PlasmaComponents.ToolTip.visible: hovered
                        onClicked: applet.openArchiveFolder()
                    }
                }

                PlasmaComponents.Switch {
                    Layout.fillWidth: true
                    text: i18n("Keep Recent Dictations across restarts")
                    checked: !!applet.settings.persist_history
                    onToggled: applet.updateSettings({ persist_history: checked })
                }
            }
        }

        // --- Section: Boosted Vocabulary ---
        PlasmaComponents.Label {
            textFormat: Text.PlainText
            text: i18n("Boosted Vocabulary (Names & Jargon)")
            font.bold: true
            font.pixelSize: Kirigami.Theme.smallFont.pixelSize
            opacity: 0.75
        }

        Rectangle {
            Layout.fillWidth: true
            radius: 6
            color: Qt.rgba(Kirigami.Theme.textColor.r, Kirigami.Theme.textColor.g, Kirigami.Theme.textColor.b, 0.05)
            implicitHeight: vocabCol.implicitHeight + Kirigami.Units.mediumSpacing * 2

            ColumnLayout {
                id: vocabCol
                anchors.fill: parent
                anchors.margins: Kirigami.Units.mediumSpacing
                spacing: Kirigami.Units.smallSpacing

                RowLayout {
                    Layout.fillWidth: true
                    spacing: 4

                    PlasmaComponents.TextField {
                        Layout.fillWidth: true
                        placeholderText: i18n("e.g. Melvor Idle, Ghostty…")
                        text: settingsView.newVocabText
                        onTextChanged: settingsView.newVocabText = text
                        onAccepted: settingsView.addVocabPhrase()
                    }

                    PlasmaComponents.Button {
                        icon.name: "list-add-symbolic"
                        text: i18n("Add")
                        enabled: settingsView.newVocabText.trim().length > 0
                        onClicked: settingsView.addVocabPhrase()
                    }
                }

                Flow {
                    Layout.fillWidth: true
                    spacing: 4
                    visible: (applet.settings.context_phrases || []).length > 0

                    Repeater {
                        model: applet.settings.context_phrases || []
                        delegate: Rectangle {
                            required property string modelData
                            radius: 4
                            color: Qt.rgba(Kirigami.Theme.highlightColor.r, Kirigami.Theme.highlightColor.g, Kirigami.Theme.highlightColor.b, 0.16)
                            implicitWidth: chipRow.implicitWidth + 10
                            implicitHeight: chipRow.implicitHeight + 4

                            RowLayout {
                                id: chipRow
                                anchors.centerIn: parent
                                spacing: 4

                                PlasmaComponents.Label {
                                    textFormat: Text.PlainText
                                    text: modelData
                                    font.pixelSize: Kirigami.Theme.smallFont.pixelSize
                                }

                                PlasmaComponents.ToolButton {
                                    Layout.preferredWidth: 16
                                    Layout.preferredHeight: 16
                                    padding: 0
                                    icon.name: "window-close-symbolic"
                                    onClicked: settingsView.removeVocabPhrase(modelData)
                                }
                            }
                        }
                    }
                }
            }
        }

        // --- Section: Feedback, Overlay & Shortcuts ---
        PlasmaComponents.Label {
            textFormat: Text.PlainText
            text: i18n("Feedback, Overlay & Controls")
            font.bold: true
            font.pixelSize: Kirigami.Theme.smallFont.pixelSize
            opacity: 0.75
        }

        Rectangle {
            Layout.fillWidth: true
            radius: 6
            color: Qt.rgba(Kirigami.Theme.textColor.r, Kirigami.Theme.textColor.g, Kirigami.Theme.textColor.b, 0.05)
            implicitHeight: featCol.implicitHeight + Kirigami.Units.mediumSpacing * 2

            ColumnLayout {
                id: featCol
                anchors.fill: parent
                anchors.margins: Kirigami.Units.mediumSpacing
                spacing: Kirigami.Units.smallSpacing

                PlasmaComponents.Switch {
                    Layout.fillWidth: true
                    text: i18n("Show a small overlay while listening")
                    checked: !!applet.cfg.showHud
                    onToggled: applet.cfg.showHud = checked
                }

                PlasmaComponents.Switch {
                    Layout.fillWidth: true
                    text: i18n("Audio chimes (start / stop / cancel)")
                    checked: !!applet.settings.chimes_enabled
                    onToggled: applet.updateSettings({ chimes_enabled: checked })
                }

                RowLayout {
                    Layout.fillWidth: true
                    visible: !!applet.settings.chimes_enabled
                    spacing: 8

                    PlasmaComponents.Label {
                        textFormat: Text.PlainText
                        text: i18n("Volume")
                        font.pixelSize: Kirigami.Theme.smallFont.pixelSize
                        opacity: 0.75
                    }

                    PlasmaComponents.Slider {
                        Layout.fillWidth: true
                        from: 0.05
                        to: 1.0
                        stepSize: 0.05
                        value: applet.settings.chimes_volume !== undefined ? applet.settings.chimes_volume : 0.35
                        onMoved: applet.updateSettings({ chimes_volume: value })
                    }
                }

                PlasmaComponents.Switch {
                    Layout.fillWidth: true
                    text: i18n("Hold a key to talk")
                    checked: !!applet.settings.portal_shortcuts_enabled
                    onToggled: applet.updateSettings({ portal_shortcuts_enabled: checked })
                }

                PlasmaComponents.Label {
                    textFormat: Text.PlainText
                    visible: !!applet.settings.portal_shortcuts_enabled
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    font.pixelSize: Math.max(9, Kirigami.Theme.smallFont.pixelSize - 1)
                    color: applet.settings.portal_shortcuts_error
                        ? Kirigami.Theme.negativeTextColor
                        : applet.settings.portal_shortcuts_active
                            ? Kirigami.Theme.positiveTextColor
                            : Kirigami.Theme.textColor
                    opacity: 0.85
                    text: applet.settings.portal_shortcuts_error
                        ? i18n("Portal error: %1", applet.settings.portal_shortcuts_error)
                        : applet.settings.portal_shortcuts_active
                            ? i18n("Portal active — customize keys in KDE System Settings → Shortcuts.")
                            : i18n("Connecting to KDE GlobalShortcuts portal…")
                }

                PlasmaComponents.Switch {
                    Layout.fillWidth: true
                    text: i18n("Hands-free auto-stop on end-of-turn")
                    checked: !!applet.settings.auto_stop_on_eou
                    onToggled: applet.updateSettings({ auto_stop_on_eou: checked })
                }

                PlasmaComponents.Switch {
                    Layout.fillWidth: true
                    text: i18n("Restore previous clipboard after paste")
                    checked: !!applet.settings.restore_clipboard
                    onToggled: applet.updateSettings({ restore_clipboard: checked })
                }

                PlasmaComponents.Switch {
                    Layout.fillWidth: true
                    text: i18n("Append trailing space after dictation")
                    checked: !!applet.settings.trailing_space
                    onToggled: applet.updateSettings({ trailing_space: checked })
                }
            }
        }
    }
}
