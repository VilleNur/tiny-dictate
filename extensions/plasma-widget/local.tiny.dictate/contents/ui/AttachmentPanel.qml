pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls as QQC2
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import org.kde.plasma.components as PlasmaComponents
import "SummaryNav.js" as SummaryNav

// Compact attachment review & management panel shared by Live Meeting mode and saved History cards.
ColumnLayout {
    id: panel
    required property var applet
    // Null/undefined for active live meeting; numeric entry ID for a saved meeting in history.
    property var entryId: null
    property string attachmentsDir: ""
    property var attachments: []
    property bool allowAnalyze: true

    property string editingId: ""
    property string previewZoomMode: "fit"
    property string confirmRemoveId: ""
    property string editTitle: ""
    property string editComment: ""
    property string editTsText: ""
    property string editSummary: ""
    property string editOcrText: ""
    property string editObsText: ""
    property string editUncText: ""

    spacing: 6

    function fileUrlFor(att, preferThumb) {
        if (!att) return ""
        const name = (preferThumb && att.thumbnail_filename) ? att.thumbnail_filename : att.filename
        return SummaryNav.buildSafeAttachmentFileUrl(panel.attachmentsDir, name)
    }

    function openEditor(att) {
        if (panel.editingId === att.id) {
            panel.editingId = ""
            panel.previewZoomMode = "fit"
            return
        }
        panel.editingId = att.id
        panel.previewZoomMode = "fit"
        panel.editTitle = att.title || ""
        panel.editComment = att.comment || ""
        panel.editTsText = panel.applet.formatMmSs(att.timestamp_secs || 0)
        const a = att.analysis || null
        panel.editSummary = a ? (a.summary || "") : ""
        panel.editOcrText = a ? (a.extracted_text || "") : ""
        panel.editObsText = a && Array.isArray(a.visual_observations) ? a.visual_observations.join("\n") : ""
        panel.editUncText = a && Array.isArray(a.uncertainty) ? a.uncertainty.join("\n") : ""
    }

    function saveEditor(att) {
        const patch = {
            title: panel.editTitle.trim(),
            comment: panel.editComment.trim(),
            timestamp_secs: panel.applet.parseMmSs(panel.editTsText, att.timestamp_secs || 0)
        }
        if (att.analysis || panel.editSummary.trim().length > 0 || panel.editOcrText.trim().length > 0 || panel.editObsText.trim().length > 0 || panel.editUncText.trim().length > 0) {
            patch.analysis_summary = panel.editSummary.trim()
            patch.analysis_extracted_text = panel.editOcrText.trim()
            patch.analysis_observations = panel.editObsText.split(/\r?\n/).map(s => s.trim()).filter(s => s.length > 0)
            patch.analysis_uncertainty = panel.editUncText.split(/\r?\n/).map(s => s.trim()).filter(s => s.length > 0)
        }
        panel.applet.updateAttachment(panel.entryId, att.id, patch)
        panel.editingId = ""
    }

    Timer {
        id: removeConfirmResetTimer
        interval: 3000
        repeat: false
        onTriggered: panel.confirmRemoveId = ""
    }

    PlasmaComponents.Label {
        textFormat: Text.PlainText
        visible: (panel.attachments || []).length === 0
        Layout.fillWidth: true
        wrapMode: Text.WordWrap
        font.pixelSize: Kirigami.Theme.smallFont.pixelSize
        opacity: 0.65
        text: i18n("No attachments yet. Capture a screenshot region, attach images from disk, or paste from clipboard.")
    }

    Repeater {
        model: panel.attachments || []
        delegate: Rectangle {
            id: attCard
            required property var modelData
            readonly property bool isEditing: panel.editingId === modelData.id
            readonly property string st: modelData.status || "pending"

            Layout.fillWidth: true
            radius: 5
            color: Qt.rgba(Kirigami.Theme.backgroundColor.r, Kirigami.Theme.backgroundColor.g, Kirigami.Theme.backgroundColor.b, 0.65)
            border.width: 1
            border.color: st === "failed"
                ? Qt.rgba(Kirigami.Theme.negativeTextColor.r, Kirigami.Theme.negativeTextColor.g, Kirigami.Theme.negativeTextColor.b, 0.45)
                : st === "analyzed"
                    ? Qt.rgba(Kirigami.Theme.positiveTextColor.r, Kirigami.Theme.positiveTextColor.g, Kirigami.Theme.positiveTextColor.b, 0.35)
                    : Qt.rgba(Kirigami.Theme.textColor.r, Kirigami.Theme.textColor.g, Kirigami.Theme.textColor.b, 0.16)
            implicitHeight: attCol.implicitHeight + 10

            ColumnLayout {
                id: attCol
                anchors.fill: parent
                anchors.margins: 5
                spacing: 4

                RowLayout {
                    Layout.fillWidth: true
                    spacing: 6

                    // Thumbnail preview (click to open full archived image)
                    Rectangle {
                        Layout.preferredWidth: 46
                        Layout.preferredHeight: 36
                        radius: 4
                        clip: true
                        color: Qt.rgba(Kirigami.Theme.textColor.r, Kirigami.Theme.textColor.g, Kirigami.Theme.textColor.b, 0.08)

                        Image {
                            anchors.fill: parent
                            asynchronous: true
                            autoTransform: true
                            cache: false
                            fillMode: Image.PreserveAspectCrop
                            sourceSize.width: 92
                            sourceSize.height: 72
                            source: panel.fileUrlFor(attCard.modelData, true)
                        }

                        MouseArea {
                            anchors.fill: parent
                            cursorShape: Qt.PointingHandCursor
                            onClicked: {
                                const url = panel.fileUrlFor(attCard.modelData, false)
                                if (url) Qt.openUrlExternally(url)
                            }
                        }
                    }

                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 1

                        RowLayout {
                            Layout.fillWidth: true
                            spacing: 4

                            PlasmaComponents.Label {
                                textFormat: Text.PlainText
                                text: "[" + panel.applet.formatMmSs(attCard.modelData.timestamp_secs || 0) + "]"
                                font.pixelSize: Math.max(9, Kirigami.Theme.smallFont.pixelSize - 1)
                                font.bold: true
                                color: Kirigami.Theme.highlightColor
                            }

                            PlasmaComponents.Label {
                                textFormat: Text.PlainText
                                text: attCard.modelData.title || attCard.modelData.filename || i18n("Attachment")
                                font.pixelSize: Kirigami.Theme.smallFont.pixelSize
                                font.bold: true
                                elide: Text.ElideRight
                                Layout.fillWidth: true
                            }
                        }

                        RowLayout {
                            Layout.fillWidth: true
                            spacing: 6

                            PlasmaComponents.Label {
                                textFormat: Text.PlainText
                                font.pixelSize: Math.max(9, Kirigami.Theme.smallFont.pixelSize - 1)
                                color: attCard.st === "analyzed"
                                    ? Kirigami.Theme.positiveTextColor
                                    : attCard.st === "failed"
                                        ? Kirigami.Theme.negativeTextColor
                                        : attCard.st === "analyzing"
                                            ? Kirigami.Theme.highlightColor
                                            : Kirigami.Theme.textColor
                                opacity: attCard.st === "pending" ? 0.65 : 0.92
                                text: {
                                    if (attCard.st === "analyzed") {
                                        const edited = attCard.modelData.analysis && attCard.modelData.analysis.user_edited
                                        return edited ? i18n("Analyzed (edited)") : i18n("Analyzed")
                                    }
                                    if (attCard.st === "analyzing") return i18n("Analyzing…")
                                    if (attCard.st === "failed") return i18n("Vision failed")
                                    return i18n("Pending analysis")
                                }
                            }

                            PlasmaComponents.Label {
                                textFormat: Text.PlainText
                                visible: (attCard.modelData.width || 0) > 0
                                font.pixelSize: Math.max(9, Kirigami.Theme.smallFont.pixelSize - 1)
                                opacity: 0.55
                                text: (attCard.modelData.width || 0) + "×" + (attCard.modelData.height || 0)
                            }
                        }
                    }

                    PlasmaComponents.CheckBox {
                        checked: attCard.modelData.include_in_ai !== false
                        PlasmaComponents.ToolTip.text: i18n("Include this attachment in AI Meeting Summary")
                        PlasmaComponents.ToolTip.visible: hovered
                        onToggled: panel.applet.updateAttachment(panel.entryId, attCard.modelData.id, { include_in_ai: checked })
                    }
                }

                // Error line if vision analysis failed
                PlasmaComponents.Label {
                    textFormat: Text.PlainText
                    visible: !!attCard.modelData.error
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    font.pixelSize: Math.max(9, Kirigami.Theme.smallFont.pixelSize - 1)
                    color: Kirigami.Theme.negativeTextColor
                    text: attCard.modelData.error || ""
                }

                // Compact preview of analyzed summary when collapsed
                PlasmaComponents.Label {
                    textFormat: Text.PlainText
                    visible: !attCard.isEditing && !!attCard.modelData.analysis && (attCard.modelData.analysis.summary || "").length > 0
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    maximumLineCount: 2
                    elide: Text.ElideRight
                    font.pixelSize: Math.max(9, Kirigami.Theme.smallFont.pixelSize - 1)
                    opacity: 0.8
                    text: attCard.modelData.analysis ? (attCard.modelData.analysis.summary || "") : ""
                }

                // Action toolbar for this attachment
                Flow {
                    Layout.fillWidth: true
                    spacing: 4

                    PlasmaComponents.Button {
                        flat: true
                        icon.name: attCard.isEditing ? "go-up-symbolic" : "document-edit-symbolic"
                        text: attCard.isEditing ? i18n("Hide") : i18n("Inspect / Edit")
                        onClicked: panel.openEditor(attCard.modelData)
                    }

                    PlasmaComponents.Button {
                        visible: panel.allowAnalyze
                        enabled: attCard.st !== "analyzing"
                        flat: true
                        icon.name: attCard.st === "analyzed" ? "view-refresh-symbolic" : "visibility-symbolic"
                        text: attCard.st === "analyzed" ? i18n("Reanalyze") : i18n("Analyze Now")
                        PlasmaComponents.ToolTip.text: i18n("Run local Qwen3-VL vision extraction on this image")
                        PlasmaComponents.ToolTip.visible: hovered
                        onClicked: panel.applet.analyzeAttachment(panel.entryId, attCard.modelData.id, attCard.st === "analyzed")
                    }

                    PlasmaComponents.Button {
                        flat: true
                        icon.name: "document-open-symbolic"
                        text: i18n("Open")
                        PlasmaComponents.ToolTip.text: i18n("Open archived attachment image")
                        PlasmaComponents.ToolTip.visible: hovered
                        onClicked: {
                            const url = panel.fileUrlFor(attCard.modelData, false)
                            if (url) Qt.openUrlExternally(url)
                        }
                    }

                    PlasmaComponents.Button {
                        readonly property bool confirming: panel.confirmRemoveId === attCard.modelData.id
                        flat: !confirming
                        highlighted: confirming
                        icon.name: confirming ? "dialog-warning-symbolic" : "edit-delete-symbolic"
                        text: confirming ? i18n("Confirm?") : i18n("Remove")
                        PlasmaComponents.ToolTip.text: confirming
                            ? i18n("Click again to remove archived copy from meeting (never deletes your original source image)")
                            : i18n("Remove archived copy from meeting (click twice to confirm; never deletes your original source image)")
                        PlasmaComponents.ToolTip.visible: hovered
                        onClicked: {
                            if (confirming) {
                                removeConfirmResetTimer.stop()
                                panel.confirmRemoveId = ""
                                panel.applet.removeAttachment(panel.entryId, attCard.modelData.id)
                            } else {
                                panel.confirmRemoveId = attCard.modelData.id
                                removeConfirmResetTimer.restart()
                            }
                        }
                    }
                }

                // Inline review & edit form (full-res zoomable original preview alongside editable title, timestamp, comment, OCR, observations, uncertainty)
                ColumnLayout {
                    visible: attCard.isEditing
                    Layout.fillWidth: true
                    spacing: 4

                    // Inline original-image inspector (loads validated stored original lazily while editing)
                    Rectangle {
                        id: previewBox
                        readonly property string fullImageUrl: attCard.isEditing ? panel.fileUrlFor(attCard.modelData, false) : ""
                        visible: fullImageUrl.length > 0
                        Layout.fillWidth: true
                        Layout.preferredHeight: Kirigami.Units.gridUnit * 11
                        radius: 4
                        clip: true
                        color: Qt.rgba(Kirigami.Theme.textColor.r, Kirigami.Theme.textColor.g, Kirigami.Theme.textColor.b, 0.06)
                        border.width: 1
                        border.color: Qt.rgba(Kirigami.Theme.textColor.r, Kirigami.Theme.textColor.g, Kirigami.Theme.textColor.b, 0.14)

                        Flickable {
                            id: previewFlick
                            objectName: "previewFlick"
                            anchors.fill: parent
                            clip: true
                            boundsBehavior: Flickable.StopAtBounds
                            interactive: panel.previewZoomMode !== "fit"
                            contentWidth: Math.max(width, previewImg.width)
                            contentHeight: Math.max(height, previewImg.height)

                            Item {
                                id: previewContent
                                objectName: "previewContent"
                                width: previewFlick.contentWidth
                                height: previewFlick.contentHeight

                                Image {
                                    id: previewImg
                                    objectName: "previewImg"
                                    anchors.centerIn: parent
                                    asynchronous: true
                                    autoTransform: true
                                    cache: false
                                    smooth: true
                                    source: previewBox.fullImageUrl
                                    fillMode: Image.PreserveAspectFit
                                    readonly property real zoomScale: panel.previewZoomMode === "200"
                                        ? 2.0
                                        : (panel.previewZoomMode === "100" ? 1.0 : 0.0)
                                    width: panel.previewZoomMode === "fit"
                                        ? previewFlick.width
                                        : (implicitWidth > 0 ? Math.round(implicitWidth * zoomScale) : previewFlick.width)
                                    height: panel.previewZoomMode === "fit"
                                        ? previewFlick.height
                                        : (implicitHeight > 0 ? Math.round(implicitHeight * zoomScale) : previewFlick.height)
                                }
                            }
                        }
                    }

                    QQC2.ButtonGroup {
                        id: zoomButtonGroup
                        exclusive: true
                    }

                    RowLayout {
                        visible: previewBox.visible
                        Layout.fillWidth: true
                        spacing: 4

                        PlasmaComponents.Button {
                            id: zoomFitBtn
                            objectName: "zoomFitBtn"
                            QQC2.ButtonGroup.group: zoomButtonGroup
                            flat: true
                            checkable: true
                            checked: panel.previewZoomMode === "fit"
                            text: i18n("Fit")
                            onClicked: {
                                panel.previewZoomMode = "fit"
                                previewFlick.contentX = 0
                                previewFlick.contentY = 0
                            }
                        }

                        PlasmaComponents.Button {
                            id: zoom100Btn
                            objectName: "zoom100Btn"
                            QQC2.ButtonGroup.group: zoomButtonGroup
                            flat: true
                            checkable: true
                            checked: panel.previewZoomMode === "100"
                            text: i18n("100%")
                            PlasmaComponents.ToolTip.text: i18n("Inspect stored original at 1:1 native pixel resolution (drag to pan)")
                            PlasmaComponents.ToolTip.visible: hovered
                            onClicked: panel.previewZoomMode = "100"
                        }

                        PlasmaComponents.Button {
                            id: zoom200Btn
                            objectName: "zoom200Btn"
                            QQC2.ButtonGroup.group: zoomButtonGroup
                            flat: true
                            checkable: true
                            checked: panel.previewZoomMode === "200"
                            text: i18n("200%")
                            PlasmaComponents.ToolTip.text: i18n("Zoom 2× into stored original to verify small digits or handwriting (drag to pan)")
                            PlasmaComponents.ToolTip.visible: hovered
                            onClicked: panel.previewZoomMode = "200"
                        }

                        Item { Layout.fillWidth: true }

                        PlasmaComponents.Button {
                            flat: true
                            icon.name: "document-open-symbolic"
                            text: i18n("Open Original")
                            PlasmaComponents.ToolTip.text: i18n("Open validated archived image in system viewer")
                            PlasmaComponents.ToolTip.visible: hovered
                            onClicked: {
                                if (previewBox.fullImageUrl) {
                                    Qt.openUrlExternally(previewBox.fullImageUrl)
                                }
                            }
                        }
                    }

                    RowLayout {
                        Layout.fillWidth: true
                        spacing: 4

                        PlasmaComponents.TextField {
                            Layout.fillWidth: true
                            placeholderText: i18n("Attachment title…")
                            text: panel.editTitle
                            onTextChanged: panel.editTitle = text
                        }

                        PlasmaComponents.TextField {
                            Layout.preferredWidth: Kirigami.Units.gridUnit * 4
                            placeholderText: "MM:SS"
                            text: panel.editTsText
                            onTextChanged: panel.editTsText = text
                        }
                    }

                    PlasmaComponents.TextField {
                        Layout.fillWidth: true
                        placeholderText: i18n("Optional comment or context…")
                        text: panel.editComment
                        onTextChanged: panel.editComment = text
                    }

                    PlasmaComponents.Label {
                        textFormat: Text.PlainText
                        text: i18n("Visual summary")
                        font.pixelSize: Math.max(9, Kirigami.Theme.smallFont.pixelSize - 1)
                        opacity: 0.72
                    }

                    PlasmaComponents.TextArea {
                        Layout.fillWidth: true
                        Layout.preferredHeight: Kirigami.Units.gridUnit * 3
                        wrapMode: TextEdit.Wrap
                        font.pixelSize: Kirigami.Theme.smallFont.pixelSize
                        placeholderText: i18n("Concise summary of what is shown…")
                        text: panel.editSummary
                        onTextChanged: panel.editSummary = text
                    }

                    PlasmaComponents.Label {
                        textFormat: Text.PlainText
                        text: i18n("Extracted text (OCR — review/fix before summary)")
                        font.pixelSize: Math.max(9, Kirigami.Theme.smallFont.pixelSize - 1)
                        opacity: 0.72
                    }

                    PlasmaComponents.TextArea {
                        Layout.fillWidth: true
                        Layout.preferredHeight: Kirigami.Units.gridUnit * 5
                        wrapMode: TextEdit.Wrap
                        font.pixelSize: Kirigami.Theme.smallFont.pixelSize
                        placeholderText: i18n("Exact visible text, numbers, dates, VAT wording…")
                        text: panel.editOcrText
                        onTextChanged: panel.editOcrText = text
                    }

                    PlasmaComponents.Label {
                        textFormat: Text.PlainText
                        text: i18n("Visual observations (one per line)")
                        font.pixelSize: Math.max(9, Kirigami.Theme.smallFont.pixelSize - 1)
                        opacity: 0.72
                    }

                    PlasmaComponents.TextArea {
                        Layout.fillWidth: true
                        Layout.preferredHeight: Kirigami.Units.gridUnit * 3
                        wrapMode: TextEdit.Wrap
                        font.pixelSize: Kirigami.Theme.smallFont.pixelSize
                        text: panel.editObsText
                        onTextChanged: panel.editObsText = text
                    }

                    PlasmaComponents.Label {
                        textFormat: Text.PlainText
                        text: i18n("Uncertain / unreadable parts (one per line)")
                        font.pixelSize: Math.max(9, Kirigami.Theme.smallFont.pixelSize - 1)
                        opacity: 0.72
                    }

                    PlasmaComponents.TextArea {
                        Layout.fillWidth: true
                        Layout.preferredHeight: Kirigami.Units.gridUnit * 2.5
                        wrapMode: TextEdit.Wrap
                        font.pixelSize: Kirigami.Theme.smallFont.pixelSize
                        text: panel.editUncText
                        onTextChanged: panel.editUncText = text
                    }

                    RowLayout {
                        Layout.fillWidth: true
                        spacing: 4

                        Item { Layout.fillWidth: true }

                        PlasmaComponents.Button {
                            text: i18n("Cancel")
                            onClicked: panel.editingId = ""
                        }

                        PlasmaComponents.Button {
                            highlighted: true
                            text: i18n("Save Edits")
                            onClicked: panel.saveEditor(attCard.modelData)
                        }
                    }
                }
            }
        }
    }
}
