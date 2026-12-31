.pragma library

// Safe, deterministic Markdown navigation helpers for Meeting Summary results.
//
// Security & safety guarantees:
// - Inspects ONLY the parsed meeting summary strictly before `## Cleaned Transcript`
//   (or a top-level `---` / `***` summary/transcript divider).
// - Ignores fenced code blocks (``` / ~~~), indented code lines (4+ spaces), and
//   blockquotes (`>`).
// - Detects `## Open Questions` strictly by heading structure + Markdown list items,
//   never by matching translated warning phrases.
// - Resolves cited attachments ONLY against the meeting's stored attachment objects
//   using BOTH original 1-based index and exact stored MM:SS timestamp, and builds
//   file:// URLs strictly from stored `attachmentsDir` + validated single-segment
//   `filename`. Never opens any path or URL taken from generated text.

function formatMmSs(secs) {
    const total = Math.max(0, Math.floor(Number(secs) || 0))
    const m = Math.floor(total / 60)
    const s = total % 60
    return (m < 10 ? "0" : "") + m + ":" + (s < 10 ? "0" : "") + s
}

function pad2(n) {
    return (n < 10 ? "0" : "") + n
}

// Formats a history entry timestamp: "HH:mm:ss" for today, "yyyy-MM-dd HH:mm" for earlier days.
function formatHistoryTimestamp(timestampMs, nowMs) {
    const ts = Number(timestampMs) || 0
    const d = new Date(ts)
    const now = new Date(nowMs !== undefined ? Number(nowMs) : Date.now())
    const sameDay =
        d.getFullYear() === now.getFullYear() &&
        d.getMonth() === now.getMonth() &&
        d.getDate() === now.getDate()
    const hh = pad2(d.getHours())
    const mm = pad2(d.getMinutes())
    if (sameDay) {
        return hh + ":" + mm + ":" + pad2(d.getSeconds())
    }
    return d.getFullYear() + "-" + pad2(d.getMonth() + 1) + "-" + pad2(d.getDate()) + " " + hh + ":" + mm
}

// Formats recording length in human-readable units (e.g. "4.2s", "18s", "2m 05s", "1h 04m").
function formatRecordingDuration(durationSecs) {
    const secs = Math.max(0, Number(durationSecs) || 0)
    if (secs < 10) {
        return secs.toFixed(1) + "s"
    }
    const total = Math.round(secs)
    if (total < 60) {
        return total + "s"
    }
    const h = Math.floor(total / 3600)
    const m = Math.floor((total % 3600) / 60)
    const s = total % 60
    if (h > 0) {
        return h + "h " + pad2(m) + "m"
    }
    return m + "m " + pad2(s) + "s"
}

function splitLinesWithOffsets(text) {
    const src = typeof text === "string" ? text : ""
    const lines = []
    let pos = 0
    while (pos <= src.length) {
        const nl = src.indexOf("\n", pos)
        const rawEnd = nl === -1 ? src.length : nl
        let contentEnd = rawEnd
        if (contentEnd > pos && src.charCodeAt(contentEnd - 1) === 13) {
            contentEnd -= 1
        }
        lines.push({
            text: src.slice(pos, contentEnd),
            start: pos,
            end: contentEnd
        })
        if (nl === -1) break
        pos = nl + 1
    }
    return lines
}

function parseFenceOpen(line) {
    const m = /^ {0,3}(`{3,}|~{3,})/.exec(line)
    if (!m) return null
    const seq = m[1]
    const ch = seq.charAt(0)
    // Backtick info strings cannot contain backticks per CommonMark.
    if (ch === "`" && line.slice(m[0].length).indexOf("`") !== -1) {
        return null
    }
    return { ch: ch, len: seq.length }
}

function isFenceClose(line, fence) {
    if (!fence) return false
    const re = fence.ch === "`"
        ? new RegExp("^ {0,3}`{" + fence.len + ",}[ \\t]*$")
        : new RegExp("^ {0,3}~{" + fence.len + ",}[ \\t]*$")
    return re.test(line)
}

function isSummaryDividerLine(trimmed) {
    return /^(-{3,}|\*{3,})$/.test(trimmed)
}

function isIndentedCode(line) {
    return /^(?: {4,}|\t)/.test(line)
}

function isBlockquote(line) {
    return /^ {0,3}>/.test(line)
}

function isListItemLine(line) {
    return /^ {0,3}(?:[-*+]|\d+[.)])[ \t]+\S/.test(line)
}

function stripInlineCodeAndLinkUrls(line) {
    // Remove inline code spans (`...`) and unescaped Markdown link/image URL targets (...),
    // keeping only human-readable prose/table text so spoofed code or URLs never match
    // while preserving Markdown-escaped brackets (e.g. `\[draft\]`) in attachment titles.
    let s = line.replace(/`[^`]*`/g, " ")
    s = s.replace(/(^|[^\\])!?\[([^\n\]]*)\]\([^)\n]*\)/g, "$1$2")
    return s
}

// Extracts top-level lines belonging ONLY to the meeting summary before `## Cleaned Transcript`
// (or a top-level `---`/`***` transcript divider). Returns null if the text is not a recognized
// meeting summary document.
function extractSummarySection(text) {
    const lines = splitLinesWithOffsets(text)
    let firstNonEmpty = -1
    for (let i = 0; i < lines.length; i++) {
        if (lines[i].text.trim().length > 0) {
            firstNonEmpty = i
            break
        }
    }
    if (firstNonEmpty < 0) return null

    const firstLine = lines[firstNonEmpty].text
    if (isIndentedCode(firstLine) || isBlockquote(firstLine)) return null
    const firstTrimmed = firstLine.trim()
    let expectedQuestionsHeading = null
    if (firstTrimmed === "# Meeting Summary") {
        expectedQuestionsHeading = "## Open Questions"
    } else if (firstTrimmed === "# Kokousyhteenveto") {
        expectedQuestionsHeading = "## Avoimet kysymykset"
    } else {
        return null
    }

    const summaryLines = []
    let fence = null
    for (let i = firstNonEmpty; i < lines.length; i++) {
        const entry = lines[i]
        const raw = entry.text
        const trimmed = raw.trim()

        if (fence) {
            if (isFenceClose(raw, fence)) {
                fence = null
            }
            summaryLines.push({
                text: raw,
                start: entry.start,
                end: entry.end,
                inFence: true,
                inQuote: false,
                indented: false
            })
            continue
        }

        const openFence = parseFenceOpen(raw)
        if (openFence) {
            fence = openFence
            summaryLines.push({
                text: raw,
                start: entry.start,
                end: entry.end,
                inFence: true,
                inQuote: false,
                indented: false
            })
            continue
        }

        const indented = isIndentedCode(raw)
        const quoted = !indented && isBlockquote(raw)

        // Stop strictly at the top-level summary/transcript boundary.
        if (!indented && !quoted) {
            if (trimmed === "## Cleaned Transcript" || trimmed === "## Siistitty litterointi") {
                break
            }
            if (i > firstNonEmpty && isSummaryDividerLine(trimmed)) {
                break
            }
        }

        summaryLines.push({
            text: raw,
            start: entry.start,
            end: entry.end,
            inFence: false,
            inQuote: quoted,
            indented: indented
        })
    }

    return {
        expectedQuestionsHeading: expectedQuestionsHeading,
        lines: summaryLines
    }
}

// Finds a safe, unambiguous, nonempty `## Open Questions` (or Finnish fallback
// `## Avoimet kysymykset`) section with at least one Markdown list item inside the
// parsed meeting summary before `## Cleaned Transcript`.
// Returns `{ charStart, lineEnd, itemCount, heading }` or `null`.
function findOpenQuestions(text) {
    const parsed = extractSummarySection(text)
    if (!parsed) return null

    const targetHeading = parsed.expectedQuestionsHeading
    const lines = parsed.lines
    const matches = []

    for (let i = 0; i < lines.length; i++) {
        const ln = lines[i]
        if (ln.inFence || ln.inQuote || ln.indented) continue
        if (ln.text.trim() === targetHeading) {
            matches.push(i)
        }
    }

    // Require an exact unique target heading in the summary; skip if missing or ambiguous.
    if (matches.length !== 1) return null

    const headingIdx = matches[0]
    let itemCount = 0
    for (let i = headingIdx + 1; i < lines.length; i++) {
        const ln = lines[i]
        if (ln.inFence || ln.inQuote || ln.indented) continue
        const trimmed = ln.text.trim()
        if (trimmed.length === 0) continue

        // Stop at the next level-1 or level-2 heading.
        if (/^ {0,3}#{1,2}[ \t]+/.test(ln.text)) {
            break
        }
        // Reject if an attachment subheading appears under Open Questions (sign of an injected heading).
        if (/^ {0,3}###[ \t]+(?:Attachment|Liite)\b/i.test(ln.text)) {
            return null
        }
        if (isListItemLine(ln.text)) {
            itemCount += 1
        }
    }

    if (itemCount <= 0) return null

    return {
        charStart: lines[headingIdx].start,
        lineEnd: lines[headingIdx].end,
        itemCount: itemCount,
        heading: targetHeading
    }
}

function isSafeAttachmentsDir(dir) {
    if (typeof dir !== "string") return false
    const trimmed = dir.trim()
    if (!trimmed.startsWith("/")) return false
    if (trimmed.indexOf("\0") !== -1) return false
    const segs = trimmed.split("/")
    for (let i = 0; i < segs.length; i++) {
        if (segs[i] === "..") return false
    }
    return true
}

function isSafeAttachmentFilename(filename) {
    if (typeof filename !== "string") return false
    const trimmed = filename.trim()
    if (trimmed.length === 0) return false
    if (trimmed === "." || trimmed === ".." || trimmed.indexOf("..") !== -1) return false
    if (trimmed.indexOf("/") !== -1 || trimmed.indexOf("\\") !== -1 || trimmed.indexOf(":") !== -1 || trimmed.indexOf("\0") !== -1) {
        return false
    }
    return /\.(?:png|jpe?g|webp)$/i.test(trimmed)
}

function buildSafeAttachmentFileUrl(attachmentsDir, filename) {
    if (!isSafeAttachmentsDir(attachmentsDir) || !isSafeAttachmentFilename(filename)) {
        return ""
    }
    const base = attachmentsDir.trim()
    const name = filename.trim()
    const fullPath = base.endsWith("/") ? (base + name) : (base + "/" + name)
    return "file://" + encodeURI(fullPath).replace(/#/g, "%23").replace(/\?/g, "%3F")
}

// Extracts reviewed attachment citations from ONLY the parsed meeting summary (before
// `## Cleaned Transcript`), and resolves them strictly against the meeting's stored
// `attachments` array using BOTH original 1-based index and exact stored MM:SS timestamp.
// Never opens or returns any path or URL taken from generated text; skips ambiguous matches.
function resolveCitedAttachments(text, attachments, attachmentsDir) {
    if (!Array.isArray(attachments) || attachments.length === 0) return []
    if (!isSafeAttachmentsDir(attachmentsDir)) return []

    const parsed = extractSummarySection(text)
    if (!parsed) return []

    // Verify stored attachment IDs are unique so identity resolution is unambiguous.
    const seenIds = {}
    const duplicateIds = {}
    for (let i = 0; i < attachments.length; i++) {
        const a = attachments[i]
        const id = a && typeof a.id === "string" ? a.id.trim() : ""
        if (id.length > 0) {
            if (seenIds[id]) duplicateIds[id] = true
            seenIds[id] = true
        }
    }

    // Track observed timestamps per cited 1-based index in order of first appearance.
    const citedOrder = []
    const timestampsByIndex = {}

    function recordCitation(idxNum, mmss) {
        if (!Number.isInteger(idxNum) || idxNum < 1) return
        if (!/^\d{2,}:[0-5]\d$/.test(mmss)) return
        const key = String(idxNum)
        if (!timestampsByIndex[key]) {
            timestampsByIndex[key] = {}
            citedOrder.push(idxNum)
        }
        timestampsByIndex[key][mmss] = true
    }

    const headingRe = /^ {0,3}#{1,4}[ \t]+(?:Attachment|Liite)[ \t]+([1-9]\d*)(?:[ \t]+[—–-][ \t]+(?:\\[\[\]\\]|[^\n\[\]])+?)?[ \t]+\[(\d{2,}:[0-5]\d)\][ \t]*$/i
    const inlineRe = /\b(?:Attachment|Liite)[ \t]+([1-9]\d*)[ \t]*(?:\[(\d{2,}:[0-5]\d)\]|,[ \t]*(\d{2,}:[0-5]\d)\b)/gi

    for (let i = 0; i < parsed.lines.length; i++) {
        const ln = parsed.lines[i]
        if (ln.inFence || ln.inQuote || ln.indented) continue
        const clean = stripInlineCodeAndLinkUrls(ln.text)

        const hm = headingRe.exec(clean)
        if (hm) {
            recordCitation(parseInt(hm[1], 10), hm[2])
            continue
        }

        inlineRe.lastIndex = 0
        let m
        while ((m = inlineRe.exec(clean)) !== null) {
            recordCitation(parseInt(m[1], 10), m[2] || m[3])
        }
    }

    const resolved = []
    for (let i = 0; i < citedOrder.length; i++) {
        const index = citedOrder[i]
        const key = String(index)
        const tsList = Object.keys(timestampsByIndex[key] || {})
        // Ambiguous if the summary cited conflicting timestamps for the same index.
        if (tsList.length !== 1) continue
        const citedTs = tsList[0]

        if (index < 1 || index > attachments.length) continue
        const att = attachments[index - 1]
        if (!att || att.include_in_ai === false) continue

        const id = typeof att.id === "string" ? att.id.trim() : ""
        if (id.length === 0 || duplicateIds[id]) continue

        const storedTs = formatMmSs(att.timestamp_secs)
        if (storedTs !== citedTs) continue

        const fileUrl = buildSafeAttachmentFileUrl(attachmentsDir, att.filename)
        if (!fileUrl) continue

        const rawTitle = (typeof att.title === "string" && att.title.trim().length > 0)
            ? att.title.trim()
            : (typeof att.filename === "string" ? att.filename.trim() : "")
        const shortTitle = rawTitle.length > 26 ? (rawTitle.slice(0, 25) + "…") : rawTitle

        resolved.push({
            index: index,
            id: id,
            timestampMmSs: storedTs,
            title: rawTitle,
            shortTitle: shortTitle,
            fileUrl: fileUrl
        })
    }

    return resolved
}

// Safely neutralizes untrusted external text for Qt Quick AutoText/StyledText controls
// (e.g. Kirigami.InlineMessage and PlasmaComponents.ToolTip) so HTML tags such as
// `<img src="http://...">` can NEVER be parsed or trigger network fetches.
function escapeRichText(raw) {
    const s = (raw === null || raw === undefined) ? "" : String(raw)
    if (s.indexOf("<") === -1 && s.indexOf(">") === -1 && s.indexOf("&") === -1) {
        return s
    }
    const escaped = s
        .replace(/&/g, "&amp;")
        .replace(/</g, "&lt;")
        .replace(/>/g, "&gt;")
        .replace(/"/g, "&quot;")
        .replace(/\r?\n/g, "<br/>")
    return "<span>" + escaped + "</span>"
}

// Safely neutralizes untrusted external text placed inside PlasmaComponents.Button labels
// (prevents Qt mnemonic `&` interpretation and neutralizes `<` / `>` angle brackets).
function escapeButtonText(raw) {
    const s = (raw === null || raw === undefined) ? "" : String(raw)
    return s
        .replace(/&/g, "&&")
        .replace(/</g, "\u2039")
        .replace(/>/g, "\u203a")
}
