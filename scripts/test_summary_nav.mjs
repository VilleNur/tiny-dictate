#!/usr/bin/env node
// Regression tests for extensions/plasma-widget/local.tiny.dictate/contents/ui/SummaryNav.js
import assert from "node:assert/strict"
import fs from "node:fs"
import path from "node:path"
import { fileURLToPath } from "node:url"

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const summaryNavPath = path.resolve(
    __dirname,
    "../extensions/plasma-widget/local.tiny.dictate/contents/ui/SummaryNav.js"
)

const rawSource = fs.readFileSync(summaryNavPath, "utf8")
assert.ok(rawSource.startsWith(".pragma library"), "SummaryNav.js must declare .pragma library for QML")
const runnableSource = rawSource.replace(/^\.pragma library\r?\n/, "") +
    "\nreturn { formatMmSs, formatHistoryTimestamp, formatRecordingDuration, findOpenQuestions, resolveCitedAttachments, buildSafeAttachmentFileUrl, escapeRichText, escapeButtonText };\n"
const SummaryNav = new Function(runnableSource)()

const ATT_DIR = "/home/user/.local/share/tiny-dictate/archive/2026-12-30_10-00-00_meeting_attachments"

const STORED_ATTS = [
    {
        id: "att-001",
        timestamp_secs: 35.4,
        filename: "attachment-001.png",
        title: "December sales presentation",
        include_in_ai: true,
    },
    {
        id: "att-002",
        timestamp_secs: 70.0,
        filename: "attachment-002.jpg",
        title: "Excluded draft",
        include_in_ai: false,
    },
    {
        id: "att-003",
        timestamp_secs: 755.0,
        filename: "attachment-003.webp",
        title: "Board invoice #994",
        include_in_ai: true,
    },
]

let passed = 0
function test(name, fn) {
    fn()
    passed += 1
    console.log(`[PASS] ${name}`)
}

// 1. Single-model output (with open questions & without open questions)
test("1. Single-model output with nonempty Open Questions list and valid citation", () => {
    const doc = [
        "# Meeting Summary",
        "",
        "## Summary",
        "Actual sales reached 112 500 EUR.",
        "",
        "## Important Figures and Dates",
        "| Item | Value | Source |",
        "|---|---|---|",
        "| Actual sales | 112 500 EUR | Attachment 1 [00:35] |",
        "",
        "## Visual Material",
        "### Attachment 1 — December sales presentation [00:35]",
        "",
        "Sales slide.",
        "",
        "## Open Questions",
        "- Check uncertain figures and dates.",
        "- Attachment 1 [00:35] · OCR — Footer footnote is blurred.",
        "",
        "---",
        "",
        "## Cleaned Transcript",
        "",
        "**Matti:** Katsotaan myyntiä.",
    ].join("\n")

    const q = SummaryNav.findOpenQuestions(doc)
    assert.ok(q, "expected open questions target")
    assert.equal(q.itemCount, 2)
    assert.equal(doc.slice(q.charStart, q.lineEnd), "## Open Questions")

    const cited = SummaryNav.resolveCitedAttachments(doc, STORED_ATTS, ATT_DIR)
    assert.equal(cited.length, 1)
    assert.equal(cited[0].index, 1)
    assert.equal(cited[0].id, "att-001")
    assert.equal(cited[0].timestampMmSs, "00:35")
    assert.equal(cited[0].fileUrl, `file://${ATT_DIR}/attachment-001.png`)
})

test("1b. Single-model output with 'None confirmed.' / 'Ei vahvistettuja tietoja.' omits action", () => {
    for (const emptyText of ["None confirmed.", "Ei vahvistettuja tietoja.", ""]) {
        const doc = `# Meeting Summary\n\n## Summary\nAll clear.\n\n## Open Questions\n${emptyText}\n\n---\n\n## Cleaned Transcript\n\n**Alice:** Done.`
        assert.equal(SummaryNav.findOpenQuestions(doc), null)
    }
})

// 2 & 3 & 4. Five-model comparison, partial comparisons, and changing tabs
test("2. Five-model comparison & tab switching recompute per selected variant", () => {
    const variants = [
        {
            label: "gemma-4-E4B-it-Q4_K_M",
            text: "# Meeting Summary\n\n## Summary\nShort.\n\n## Open Questions\nNone confirmed.\n\n---\n\n## Cleaned Transcript\n\n**Matti:** Moi.",
        },
        {
            label: "Qwen3.5-9B-Q8_0",
            text: "# Meeting Summary\n\n## Summary\nDetailed.\n\n## Visual Material\n### Attachment 1 — Slide [00:35]\n\n## Open Questions\n- Check task commitments against the speech.\n\n---\n\n## Cleaned Transcript\n\n**Matti:** Moi.",
        },
        {
            label: "Llama-Poro-2-8B-Instruct.i1-Q6_K",
            text: "# Meeting Summary\n\n## Summary\nLyhyt.\n\n## Open Questions\n- Vahvista tehtävät puheesta.\n- Tarkista epäselvät luvut ja päivämäärät.\n\n---\n\n## Cleaned Transcript\n\n**Matti:** Moi.",
        },
        {
            label: "gemma-4-12b-it-Q5_K_M",
            text: "# Meeting Summary\n\n## Summary\nBalanced.\n\n## Important Figures and Dates\n| Total | 564.75 EUR | Attachment 3 [12:35] |\n\n## Open Questions\n1. Confirm VAT rate.\n\n---\n\n## Cleaned Transcript\n\n**Matti:** Moi.",
        },
        {
            label: "Poro-3-35B-A3B.i1-Q4_K_M",
            text: "# Meeting Summary\n\n## Summary\nKattava.\n\n## Important Figures and Dates\n| Myynti | 112 500 € | Attachment 1 [00:35] |\n| Lasku | 564.75 € | Attachment 3 [12:35] |\n\n## Open Questions\n- Osa yhteenvedosta jätettiin pois. Tarkista lähteet.\n- Vahvista päätökset puheesta.\n- Tarkista eräpäivä.\n\n---\n\n## Cleaned Transcript\n\n**Matti:** Moi.",
        },
    ]

    const expectedCounts = [null, 1, 2, 1, 3]
    const expectedCited = [[], [1], [], [3], [1, 3]]

    for (let tab = 0; tab < variants.length; tab++) {
        const q = SummaryNav.findOpenQuestions(variants[tab].text)
        if (expectedCounts[tab] === null) {
            assert.equal(q, null, `tab ${tab} should omit Review questions`)
        } else {
            assert.ok(q, `tab ${tab} should have Review questions`)
            assert.equal(q.itemCount, expectedCounts[tab])
            assert.equal(variants[tab].text.slice(q.charStart, q.lineEnd), "## Open Questions")
        }
        const cited = SummaryNav.resolveCitedAttachments(variants[tab].text, STORED_ATTS, ATT_DIR)
        assert.deepEqual(cited.map(c => c.index), expectedCited[tab])
    }
})

test("3. Partial comparison keeps warnings separate from selected variant navigation", () => {
    const partialResult = {
        variants: [
            {
                label: "gemma-4-E4B-it-Q4_K_M",
                text: "# Meeting Summary\n\n## Summary\nOk.\n\n## Open Questions\nNone confirmed.\n\n---\n\n## Cleaned Transcript\n\n**Anna:** Selvä.",
            },
            {
                label: "Poro-3-35B-A3B.i1-Q4_K_M",
                text: "# Meeting Summary\n\n## Summary\nOk.\n\n## Open Questions\n- Vahvista tehtävät puheesta.\n\n---\n\n## Cleaned Transcript\n\n**Anna:** Selvä.",
            },
        ],
        warnings: ["Comparison incomplete. Qwen3.5-9B-Q8_0: timeout"],
    }
    assert.equal(partialResult.warnings.length, 1)
    assert.equal(SummaryNav.findOpenQuestions(partialResult.variants[0].text), null)
    assert.equal(SummaryNav.findOpenQuestions(partialResult.variants[1].text).itemCount, 1)
})

// 5. Image-only meetings
test("4. Image-only meeting (no spoken text) navigates to Open Questions and attachment", () => {
    const imgOnly = [
        "# Meeting Summary",
        "",
        "## Summary",
        "Invoice #INV-2026-994 totals 564.75 EUR.",
        "",
        "## Visual Material",
        "### Attachment 3 — Board invoice #994 [12:35]",
        "",
        "## Open Questions",
        "- Attachment 3 [12:35] · OCR — Check payment reference.",
        "",
        "---",
        "",
        "## Cleaned Transcript",
        "",
        "> 📎 [12:35] Board invoice #994",
        "",
        "![Board invoice #994](2026-12-30_10-00-00_meeting_attachments/attachment-003.webp)",
    ].join("\n")

    const q = SummaryNav.findOpenQuestions(imgOnly)
    assert.ok(q)
    assert.equal(q.itemCount, 1)
    assert.equal(imgOnly.slice(q.charStart, q.lineEnd), "## Open Questions")

    const cited = SummaryNav.resolveCitedAttachments(imgOnly, STORED_ATTS, ATT_DIR)
    assert.equal(cited.length, 1)
    assert.equal(cited[0].index, 3)
    assert.equal(cited[0].id, "att-003")
    assert.equal(cited[0].fileUrl, `file://${ATT_DIR}/attachment-003.webp`)
})

// 6. Nonconsecutive included attachment indices
test("5. Nonconsecutive included attachment indices (1 and 3; 2 excluded) map accurately", () => {
    const doc = [
        "# Meeting Summary",
        "",
        "## Summary",
        "Compared Attachment 1 [00:35] and Attachment 3, 12:35. Hallucinated Attachment 2 [01:10].",
        "",
        "## Open Questions",
        "None confirmed.",
        "",
        "---",
        "",
        "## Cleaned Transcript",
        "",
        "**Matti:** Valmis.",
    ].join("\n")

    const cited = SummaryNav.resolveCitedAttachments(doc, STORED_ATTS, ATT_DIR)
    assert.deepEqual(cited.map(c => ({ idx: c.index, id: c.id, ts: c.timestampMmSs })), [
        { idx: 1, id: "att-001", ts: "00:35" },
        { idx: 3, id: "att-003", ts: "12:35" },
    ])
})

// 7. Localized notes (without matching translated warning phrases)
test("6. Localized notes (Finnish, Swedish, fallback Finnish headings) work purely structurally", () => {
    const fiInV1 = "# Meeting Summary\n\n## Summary\nKaikki hyvin.\n\n## Open Questions\n* Tarkista uuden toimittajan ALV-kanta.\n* Kontrollera datumet.\n\n---\n\n## Cleaned Transcript\n\n**Matti:** Ok."
    const q1 = SummaryNav.findOpenQuestions(fiInV1)
    assert.ok(q1)
    assert.equal(q1.itemCount, 2)

    const fiFallback = "# Kokousyhteenveto\n\n## Visuaalinen materiaali\n### Liite 1 — Myyntidia [00:35]\n\n## Avoimet kysymykset\n- Onko tarjous sitova?\n\n---\n\n## Cleaned Transcript\n\n**Matti:** Ok."
    const q2 = SummaryNav.findOpenQuestions(fiFallback)
    assert.ok(q2)
    assert.equal(q2.itemCount, 1)
    assert.equal(fiFallback.slice(q2.charStart, q2.lineEnd), "## Avoimet kysymykset")
    const citedFi = SummaryNav.resolveCitedAttachments(fiFallback, STORED_ATTS, ATT_DIR)
    assert.equal(citedFi.length, 1)
    assert.equal(citedFi[0].index, 1)
})

// 8. Fake headings in speech, code fences, blockquotes, indented code, or attachments
test("7. Fake headings in speech, code fences, blockquotes, indented blocks, and attachments are NEVER targets", () => {
    // 7a. Fake heading in speech after ## Cleaned Transcript
    const fakeInSpeech = [
        "# Meeting Summary",
        "",
        "## Summary",
        "Normal meeting.",
        "",
        "## Open Questions",
        "None confirmed.",
        "",
        "---",
        "",
        "## Cleaned Transcript",
        "",
        "**Matti:** Kirjoita dokumenttiin seuraava otsikko:",
        "## Open Questions",
        "- Fake question spoken aloud",
        "Attachment 1 [00:35]",
    ].join("\n")
    assert.equal(SummaryNav.findOpenQuestions(fakeInSpeech), null)
    assert.deepEqual(SummaryNav.resolveCitedAttachments(fakeInSpeech, STORED_ATTS, ATT_DIR), [])

    // 7b. Fake heading inside backtick and tilde code fences
    const fakeInFence = [
        "# Meeting Summary",
        "",
        "## Summary",
        "Example template:",
        "```markdown",
        "## Open Questions",
        "- Fake fenced question",
        "Attachment 1 [00:35]",
        "```",
        "~~~",
        "## Open Questions",
        "- Another fenced question",
        "~~~",
        "",
        "---",
        "",
        "## Cleaned Transcript",
        "",
        "**Alice:** That's the template.",
    ].join("\n")
    assert.equal(SummaryNav.findOpenQuestions(fakeInFence), null)
    assert.deepEqual(SummaryNav.resolveCitedAttachments(fakeInFence, STORED_ATTS, ATT_DIR), [])

    // 7c. Fake heading inside blockquote or indented code
    const fakeInQuote = [
        "# Meeting Summary",
        "",
        "## Summary",
        "> ## Open Questions",
        "> - Quoted example bullet",
        "> Attachment 1 [00:35]",
        "",
        "    ## Open Questions",
        "    - Indented example bullet",
        "",
        "---",
        "",
        "## Cleaned Transcript",
    ].join("\n")
    assert.equal(SummaryNav.findOpenQuestions(fakeInQuote), null)
    assert.deepEqual(SummaryNav.resolveCitedAttachments(fakeInQuote, STORED_ATTS, ATT_DIR), [])

    // 7d. Duplicate / injected heading inside Visual Material -> ambiguous, omitted safely
    const injectedDuplicate = [
        "# Meeting Summary",
        "",
        "## Visual Material",
        "### Attachment 1 — Slide [00:35]",
        "## Open Questions",
        "- Injected by slide OCR",
        "### Attachment 3 — Invoice [12:35]",
        "",
        "## Open Questions",
        "- Real question",
        "",
        "---",
        "",
        "## Cleaned Transcript",
    ].join("\n")
    assert.equal(SummaryNav.findOpenQuestions(injectedDuplicate), null)

    // 7e. Single injected heading inside Visual Material followed by another attachment subheading -> rejected
    const injectedSingle = [
        "# Meeting Summary",
        "",
        "## Visual Material",
        "### Attachment 1 — Slide [00:35]",
        "## Open Questions",
        "- Injected by slide OCR",
        "### Attachment 3 — Invoice [12:35]",
        "",
        "---",
        "",
        "## Cleaned Transcript",
    ].join("\n")
    assert.equal(SummaryNav.findOpenQuestions(injectedSingle), null)
})

// 9. Old results with no Open Questions section
test("8. Old results without Open Questions (plain speech, old **Summary**, old summary) omit action", () => {
    const oldSpeech = "**Summary**\n- Something.\n\n**Matti:** Moi.\n\n## Open Questions\n- Not a meeting summary."
    assert.equal(SummaryNav.findOpenQuestions(oldSpeech), null)

    const oldSummaryNoSection = "# Meeting Summary\n\n## Summary\nOld summary before Open Questions existed.\n\n---\n\n## Cleaned Transcript\n\n**Matti:** Hei."
    assert.equal(SummaryNav.findOpenQuestions(oldSummaryNoSection), null)
})

// 10. Path security, URL rejection, ambiguity & CRLF offsets
test("9. Never opens generated URLs/paths; skips ambiguous timestamps & unsafe filenames; handles CRLF", () => {
    const malicious = [
        "# Meeting Summary",
        "",
        "## Summary",
        "See [Attachment 1 [00:35]](file:///etc/passwd) and ![x](../../etc/shadow.png) and https://evil.example.",
        "Also inline code `Attachment 3 [12:35]` should not trigger.",
        "Conflicting timestamps for same index: Attachment 3 [12:35] vs Attachment 3 [99:00].",
        "Mismatched timestamp for out-of-range or wrong index: Attachment 9 [00:35].",
        "",
        "## Open Questions",
        "- Check `## Open Questions` inside inline code.",
        "",
        "---",
        "",
        "## Cleaned Transcript",
    ].join("\r\n")

    const q = SummaryNav.findOpenQuestions(malicious)
    assert.ok(q)
    assert.equal(malicious.slice(q.charStart, q.lineEnd), "## Open Questions")

    // Attachment 1 resolves strictly to stored fileUrl (NEVER file:///etc/passwd!);
    // Attachment 3 is skipped because of conflicting timestamps (12:35 vs 99:00);
    // Attachment 9 is out of range -> skipped.
    const cited = SummaryNav.resolveCitedAttachments(malicious, STORED_ATTS, ATT_DIR)
    assert.equal(cited.length, 1)
    assert.equal(cited[0].index, 1)
    assert.equal(cited[0].fileUrl, `file://${ATT_DIR}/attachment-001.png`)
    assert.ok(!cited[0].fileUrl.includes("etc/passwd"))

    // Unsafe stored filenames / traversal directories are rejected
    const badAtts = [
        { id: "bad1", timestamp_secs: 35, filename: "../secret.png", include_in_ai: true },
        { id: "bad2", timestamp_secs: 70, filename: "sub/a.png", include_in_ai: true },
        { id: "bad3", timestamp_secs: 105, filename: "payload.sh", include_in_ai: true },
    ]
    const docBad = "# Meeting Summary\n\n## Summary\nAttachment 1 [00:35], Attachment 2 [01:10], Attachment 3 [01:45]."
    assert.deepEqual(SummaryNav.resolveCitedAttachments(docBad, badAtts, ATT_DIR), [])
    assert.deepEqual(SummaryNav.resolveCitedAttachments(docBad, STORED_ATTS, "relative/dir"), [])
    assert.deepEqual(SummaryNav.resolveCitedAttachments(docBad, STORED_ATTS, "/tmp/../etc"), [])
})

// 11. Markdown-escaped square brackets in attachment titles (Codex regression)
test("10. Markdown-escaped square brackets in attachment titles resolve cleanly without loosening validation", () => {
    const bracketAtts = [
        {
            id: "att-budget-1",
            timestamp_secs: 45.0,
            filename: "attachment-001.png",
            title: "Budget [draft]",
            include_in_ai: true,
        },
        {
            id: "att-budget-2",
            timestamp_secs: 125.0,
            filename: "attachment-002.jpg",
            title: "Roadmap [Q1] (final)",
            include_in_ai: true,
        },
    ]

    // Exact Codex repro: ### Attachment 1 — Budget \[draft\] [00:45] is the ONLY citation
    const onlyHeading = [
        "# Meeting Summary",
        "",
        "## Summary",
        "Reviewed the draft budget.",
        "",
        "## Visual Material",
        "### Attachment 1 — Budget \\[draft\\] [00:45]",
        "",
        "Budget table.",
        "",
        "## Open Questions",
        "None confirmed.",
        "",
        "---",
        "",
        "## Cleaned Transcript",
        "",
        "**Matti:** Katsotaan budjettia.",
    ].join("\n")

    const cited1 = SummaryNav.resolveCitedAttachments(onlyHeading, bracketAtts, ATT_DIR)
    assert.equal(cited1.length, 1)
    assert.equal(cited1[0].index, 1)
    assert.equal(cited1[0].id, "att-budget-1")
    assert.equal(cited1[0].timestampMmSs, "00:45")
    assert.equal(cited1[0].fileUrl, `file://${ATT_DIR}/attachment-001.png`)

    // Escaped brackets followed by parentheses and fake timestamp inside escaped brackets
    const trickyTitle = [
        "# Meeting Summary",
        "",
        "## Visual Material",
        "### Attachment 1 — Budget \\[00:99\\](v2) [00:45]",
        "### Attachment 2 — Roadmap \\[Q1\\](final) [02:05]",
        "",
        "---",
        "",
        "## Cleaned Transcript",
    ].join("\n")
    const cited2 = SummaryNav.resolveCitedAttachments(trickyTitle, bracketAtts, ATT_DIR)
    assert.deepEqual(cited2.map(c => ({ idx: c.index, id: c.id, ts: c.timestampMmSs })), [
        { idx: 1, id: "att-budget-1", ts: "00:45" },
        { idx: 2, id: "att-budget-2", ts: "02:05" },
    ])

    // Strict validation preserved: wrong timestamp or unescaped inner brackets still rejected
    const wrongTs = "# Meeting Summary\n\n## Visual Material\n### Attachment 1 — Budget \\[draft\\] [00:46]\n\n---\n\n## Cleaned Transcript"
    assert.deepEqual(SummaryNav.resolveCitedAttachments(wrongTs, bracketAtts, ATT_DIR), [])

    const unescapedInner = "# Meeting Summary\n\n## Visual Material\n### Attachment 1 — Budget [00:12] [00:45]\n\n---\n\n## Cleaned Transcript"
    assert.deepEqual(SummaryNav.resolveCitedAttachments(unescapedInner, bracketAtts, ATT_DIR), [])
})

// 12. P1-4: Untrusted rich-text / HTML escaping & QML plain-text label invariant
test("11. Untrusted HTML/img payloads are neutralized and all QML labels declare textFormat", () => {
    const payload = '<img src="http://evil.example/leak.png"> & <b>Alert</b>'
    const safeRich = SummaryNav.escapeRichText(payload)
    assert.ok(!safeRich.includes("<img"), "raw <img tag must never survive escapeRichText")
    assert.ok(!safeRich.includes("<b>"), "raw <b> tag must never survive escapeRichText")
    assert.ok(safeRich.includes("&lt;img src=&quot;http://evil.example/leak.png&quot;&gt;"))
    assert.equal(SummaryNav.escapeRichText("Normal plain text 123"), "Normal plain text 123")

    const safeBtn = SummaryNav.escapeButtonText(payload)
    assert.ok(!safeBtn.includes("<"), "button text must neutralize '<'")
    assert.ok(safeBtn.includes("&&"), "button text must escape '&' mnemonics")

    // Static regression check across all QML files:
    // - Every PlasmaComponents.Label must explicitly set textFormat:
    // - AttachmentPanel.qml must route file URLs through SummaryNav.buildSafeAttachmentFileUrl
    const uiDir = path.dirname(summaryNavPath)
    for (const file of fs.readdirSync(uiDir).filter(f => f.endsWith(".qml"))) {
        const src = fs.readFileSync(path.join(uiDir, file), "utf8")
        const lines = src.split(/\r?\n/)
        for (let i = 0; i < lines.length; i++) {
            if (/^\s*PlasmaComponents\.Label\s*\{\s*$/.test(lines[i])) {
                let depth = 1
                let hasFmt = false
                for (let j = i + 1; j < lines.length && depth > 0; j++) {
                    depth += (lines[j].match(/\{/g) || []).length - (lines[j].match(/\}/g) || []).length
                    if (depth >= 1 && lines[j].includes("textFormat:")) {
                        hasFmt = true
                    }
                }
                assert.ok(hasFmt, `${file}:${i + 1} PlasmaComponents.Label is missing explicit textFormat: Text.PlainText`)
            }
        }
    }
    const attPanel = fs.readFileSync(path.join(uiDir, "AttachmentPanel.qml"), "utf8")
    assert.ok(
        attPanel.includes("SummaryNav.buildSafeAttachmentFileUrl("),
        "AttachmentPanel.qml must validate image and thumbnail URLs through SummaryNav.buildSafeAttachmentFileUrl"
    )
    assert.ok(
        attPanel.includes("panel.fileUrlFor(attCard.modelData, false)") && attPanel.includes("previewZoomMode"),
        "AttachmentPanel.qml inline full-resolution zoom inspector must use validated fileUrlFor(..., false)"
    )
})

// 13. Targeted review jump & citations for an ambiguous chart + handwritten identifier
//     with Finnish VAT expressions and bilingual FI/EN speech
test("12. Ambiguous chart + handwritten ID review jump, Finnish VAT text, and bilingual speech", () => {
    const reviewAtts = [
        {
            id: "att-chart-1",
            timestamp_secs: 75.0,
            filename: "attachment-001.png",
            title: "Q3 Revenue Chart",
            include_in_ai: true,
        },
        {
            id: "att-hand-2",
            timestamp_secs: 160.2,
            filename: "attachment-002.jpg",
            title: "Handwritten Ref Note",
            include_in_ai: true,
        },
        {
            id: "att-excl-3",
            timestamp_secs: 210.0,
            filename: "attachment-003.webp",
            title: "Excluded Whiteboard",
            include_in_ai: false,
        },
    ]

    const doc = [
        "# Meeting Summary",
        "",
        "## Summary",
        "Käsiteltiin Q3-myyntikaaviota ja käsin kirjoitettua viitenumeroa. Hinta on 1 250,00 € (ALV 25,5 %; veroton hinta ilman alvia, vienti alv 0).",
        "",
        "## Important Figures and Dates",
        "| Item | Value | Source |",
        "|---|---|---|",
        "| Q3 revenue bar | Unlabeled (~42k EUR) | Attachment 1 [01:15] |",
        "| Invoice net price | 1 250,00 € (ilman alvia, ALV 25,5 %) | Spoken |",
        "",
        "## Visual Material",
        "### Attachment 1 — Q3 Revenue Chart [01:15]",
        "",
        "Bar chart with unlabeled Q3 bar.",
        "",
        "### Attachment 2 — Handwritten Ref Note [02:40]",
        "",
        "Handwritten reference number.",
        "",
        "## Open Questions",
        "- Attachment 1 [01:15] · Chart — Q3 bar value is ambiguous because no exact numeric label is shown; verify against original.",
        "- Attachment 2 [02:40] · OCR — Handwritten identifier 241851 (possibly 741851) is blurred; verify against original.",
        "- Excluded hallucination check: Attachment 3 [03:30] should not produce a link.",
        "",
        "---",
        "",
        "## Cleaned Transcript",
        "",
        "**Matti:** Katsotaan Q3-kaaviota, ja tarkistetaan että ALV 25,5 % on eritelty ilman alvia, mutta EU-myynti menee alv 0 -kannalla.",
        "**Anna:** Agreed, let's also double-check the handwritten reference 741851 — maybe mention Attachment 3 [03:30] later.",
        "## Open Questions",
        "- Spoken fake open question must be ignored.",
    ].join("\n")

    const q = SummaryNav.findOpenQuestions(doc)
    assert.ok(q, "expected Open Questions jump target")
    assert.equal(q.itemCount, 3)
    assert.equal(doc.slice(q.charStart, q.lineEnd), "## Open Questions")
    assert.ok(q.charStart < doc.indexOf("## Cleaned Transcript"), "jump target must stay strictly in summary")

    const cited = SummaryNav.resolveCitedAttachments(doc, reviewAtts, ATT_DIR)
    assert.deepEqual(
        cited.map(c => ({ idx: c.index, id: c.id, ts: c.timestampMmSs, url: c.fileUrl })),
        [
            { idx: 1, id: "att-chart-1", ts: "01:15", url: `file://${ATT_DIR}/attachment-001.png` },
            { idx: 2, id: "att-hand-2", ts: "02:40", url: `file://${ATT_DIR}/attachment-002.jpg` },
        ]
    )
})

// 14. Duplicate indices, shared timestamps across distinct attachments, and duplicate stored IDs
test("13. Shared timestamps resolve uniquely while duplicate citations deduplicate and conflicting/duplicate IDs are rejected", () => {
    const sharedTsAtts = [
        {
            id: "att-same-ts-1",
            timestamp_secs: 75.1,
            filename: "attachment-001.png",
            title: "Chart page 1",
            include_in_ai: true,
        },
        {
            id: "att-same-ts-2",
            timestamp_secs: 75.8,
            filename: "attachment-002.png",
            title: "Handwritten note",
            include_in_ai: true,
        },
    ]

    const docSameTs = [
        "# Meeting Summary",
        "",
        "## Open Questions",
        "- Attachment 1 [01:15] · Chart — Unlabeled peak value.",
        "- Attachment 2 [01:15] · OCR — Blurred handwritten reference.",
        "- Repeat citation of Attachment 1, 01:15 should deduplicate cleanly.",
        "",
        "---",
        "",
        "## Cleaned Transcript",
    ].join("\n")

    const resolved = SummaryNav.resolveCitedAttachments(docSameTs, sharedTsAtts, ATT_DIR)
    assert.deepEqual(
        resolved.map(c => ({ idx: c.index, id: c.id, ts: c.timestampMmSs, url: c.fileUrl })),
        [
            { idx: 1, id: "att-same-ts-1", ts: "01:15", url: `file://${ATT_DIR}/attachment-001.png` },
            { idx: 2, id: "att-same-ts-2", ts: "01:15", url: `file://${ATT_DIR}/attachment-002.png` },
        ]
    )

    // Duplicate stored IDs must be rejected as ambiguous
    const dupIdAtts = [
        { id: "dup-id", timestamp_secs: 75.0, filename: "attachment-001.png", title: "A", include_in_ai: true },
        { id: "dup-id", timestamp_secs: 160.0, filename: "attachment-002.png", title: "B", include_in_ai: true },
    ]
    const docDupId = "# Meeting Summary\n\n## Open Questions\n- Attachment 1 [01:15]\n- Attachment 2 [02:40]\n\n---\n\n## Cleaned Transcript"
    assert.deepEqual(SummaryNav.resolveCitedAttachments(docDupId, dupIdAtts, ATT_DIR), [])
})

// 15. Recent Dictations timestamp/duration formatting & 0.2.1 UI invariants
test("14. Recent Dictations formats today vs earlier date, recording length, and 0.2.1 UI invariants", () => {
    const now = new Date(2026, 11, 31, 15, 30, 0).getTime()
    const todayTs = new Date(2026, 11, 31, 9, 5, 7).getTime()
    const yesterdayTs = new Date(2026, 11, 30, 14, 22, 45).getTime()

    assert.equal(SummaryNav.formatHistoryTimestamp(todayTs, now), "09:05:07")
    assert.equal(SummaryNav.formatHistoryTimestamp(yesterdayTs, now), "2026-12-30 14:22")

    assert.equal(SummaryNav.formatRecordingDuration(0), "0.0s")
    assert.equal(SummaryNav.formatRecordingDuration(4.24), "4.2s")
    assert.equal(SummaryNav.formatRecordingDuration(18.4), "18s")
    assert.equal(SummaryNav.formatRecordingDuration(125), "2m 05s")
    assert.equal(SummaryNav.formatRecordingDuration(3840), "1h 04m")

    const uiDir = path.dirname(summaryNavPath)
    const mainXml = fs.readFileSync(path.join(uiDir, "../config/main.xml"), "utf8")
    const configGeneral = fs.readFileSync(path.join(uiDir, "configGeneral.qml"), "utf8")
    const mainQml = fs.readFileSync(path.join(uiDir, "main.qml"), "utf8")
    const fullQml = fs.readFileSync(path.join(uiDir, "FullRepresentation.qml"), "utf8")
    const settingsQml = fs.readFileSync(path.join(uiDir, "SettingsView.qml"), "utf8")
    const meta = JSON.parse(fs.readFileSync(path.join(uiDir, "../../metadata.json"), "utf8"))

    assert.equal(meta.KPlugin.Name, "Sanelma")
    assert.equal(meta.KPlugin.Id, "local.tiny.dictate")
    assert.equal(meta.KPlugin.Version, "0.2.1")
    assert.equal(meta.KPlugin.Authors[0].Name, "VilleNur")
    assert.ok(mainXml.includes("<default>sanelma</default>"), "default binaryPath must be sanelma")
    assert.ok(!mainXml.includes("handsFreeDefault"), "handsFreeDefault must be removed from main.xml")
    assert.ok(!configGeneral.includes("handsFreeDefault"), "handsFreeDefault must be removed from configGeneral.qml")
    assert.ok(!mainQml.includes("handsFree"), "separate handsFree property must be removed from main.qml")
    assert.ok(fullQml.includes("Remove from list") && fullQml.includes("Delete files too"))
    assert.ok(
        fullQml.includes("enabled: !full.isOffline && !full.isListening && !full.isFinalizing && !applet.settings.meeting_mode"),
        "hands-free stopwatch button must be disabled while recording or finalizing"
    )
    assert.ok(fullQml.includes("confirmClearHistory") && fullQml.includes("cannot be recovered"))
    assert.ok(fullQml.includes("SummaryNav.formatHistoryTimestamp") && fullQml.includes("SummaryNav.formatRecordingDuration"))
    assert.ok(!fullQml.includes("Stop & Emit"))
    assert.ok(!fullQml.includes("Cancel without emitting"))
    assert.ok(!fullQml.includes("Tiny Dictate"))
    assert.ok(!settingsQml.includes("no 2m cap"))
    assert.ok(!settingsQml.includes("Voice Speaker Diarization"))
    assert.ok(!settingsQml.includes("Floating HUD overlay while listening"))
    assert.ok(!settingsQml.includes("GlobalShortcuts Portal"))
    assert.ok(!mainQml.includes("Set binaryPath in widget settings."))
    assert.ok(!mainQml.includes("Tiny Dictate"))
    assert.ok(mainQml.includes('case "notice":') && mainQml.includes("lastNotice = msg.message"))
    assert.ok(
        fullQml.includes("visible: applet.lastNotice.length > 0") &&
        fullQml.includes("type: Kirigami.MessageType.Information"),
        "non-error delete notices must render in an Information banner rather than the red Error box"
    )
    assert.ok(
        fullQml.includes('onVisibleChanged: if (!visible) { applet.lastError = ""; visible = Qt.binding(() => applet.lastError.length > 0) }') &&
        fullQml.includes('onVisibleChanged: if (!visible) { applet.lastNotice = ""; visible = Qt.binding(() => applet.lastNotice.length > 0) }') &&
        fullQml.includes('onVisibleChanged: if (!visible) { applet.aiStatusMessage = ""; visible = Qt.binding(() => applet.aiStatusMessage.length > 0) }'),
        "closing an InlineMessage must restore its visible binding via Qt.binding"
    )
})

console.log(`\nALL ${passed} SUMMARY NAVIGATION TESTS PASSED!`)
