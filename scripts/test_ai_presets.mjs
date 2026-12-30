#!/usr/bin/env node
// Regression tests for extensions/plasma-widget/local.tiny.dictate/contents/ui/AiPresets.js
// Covers Quick Compare (2 & 3 models), Compare All (4 & 5 models), flag-order independence,
// strict custom fallback for invalid/wrapped/duplicate/shell commands, both Poro 3 toggles,
// old saved settings, and Settings reopen persistence.
import assert from "node:assert/strict"
import { execFileSync } from "node:child_process"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import { fileURLToPath } from "node:url"
import zlib from "node:zlib"

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const uiDir = path.resolve(__dirname, "../extensions/plasma-widget/local.tiny.dictate/contents/ui")
const aiPresetsPath = path.join(uiDir, "AiPresets.js")

const rawSource = fs.readFileSync(aiPresetsPath, "utf8")
assert.ok(rawSource.startsWith(".pragma library"), "AiPresets.js must declare .pragma library for QML")
const runnableSource =
    rawSource.replace(/^\.pragma library\r?\n/, "") +
    "\nreturn { aiHelperCommand, currentAiPreset, isQuickComparePreset, isStandardComparePreset, isComparePreset, isPoro3IncludedInCompare, presetWithPoro3, shortModelLabel, modelPresetForLabel };\n"
const AiPresets = new Function(runnableSource)()

const HELPER = "/home/user/.local/bin/tiny-dictate-cleanup"

let passed = 0
function test(name, fn) {
    fn()
    passed += 1
    console.log(`[PASS] ${name}`)
}

test("1. aiHelperCommand generates exact commands using detected helper path", () => {
    assert.equal(AiPresets.aiHelperCommand("compare_quick", HELPER), `${HELPER} --compare --quick`)
    assert.equal(
        AiPresets.aiHelperCommand("compare_quick_poro3", HELPER),
        `${HELPER} --compare --quick --include-poro3`
    )
    assert.equal(AiPresets.aiHelperCommand("compare", HELPER), `${HELPER} --compare`)
    assert.equal(
        AiPresets.aiHelperCommand("compare5", HELPER),
        `${HELPER} --compare --include-poro3`
    )
    assert.equal(AiPresets.aiHelperCommand("gemma", HELPER), HELPER)
    assert.equal(AiPresets.aiHelperCommand("gemma12", HELPER), `${HELPER} --model gemma12`)
    assert.equal(AiPresets.aiHelperCommand("poro", HELPER), `${HELPER} --model poro`)
    assert.equal(AiPresets.aiHelperCommand("poro3", HELPER), `${HELPER} --model poro3`)
    assert.equal(AiPresets.aiHelperCommand("qwen", HELPER), `${HELPER} --model qwen`)
    assert.equal(AiPresets.aiHelperCommand("off", HELPER), "")

    // Default fallback when ai_helper_path is null/empty
    assert.equal(AiPresets.aiHelperCommand("compare_quick", null), "tiny-dictate-cleanup --compare --quick")
    assert.equal(
        AiPresets.aiHelperCommand("compare_quick_poro3", ""),
        "tiny-dictate-cleanup --compare --quick --include-poro3"
    )

    // Path with spaces is single-quoted and round-trips cleanly through currentAiPreset
    const spaced = "/opt/local ai/tiny-dictate-cleanup"
    const cmd = AiPresets.aiHelperCommand("compare_quick", spaced)
    assert.equal(cmd, "'/opt/local ai/tiny-dictate-cleanup' --compare --quick")
    assert.equal(AiPresets.currentAiPreset(cmd), "compare_quick")
})

test("2. currentAiPreset recognizes all supported flag orders for 2, 3, 4, and 5-model compare", () => {
    // 2-model Quick compare (both orders)
    assert.equal(AiPresets.currentAiPreset(`${HELPER} --compare --quick`), "compare_quick")
    assert.equal(AiPresets.currentAiPreset(`${HELPER} --quick --compare`), "compare_quick")
    assert.equal(AiPresets.currentAiPreset("tiny-dictate-cleanup --quick --compare"), "compare_quick")

    // 3-model Quick compare with Poro 3 (all 6 permutations)
    const perms3 = [
        "--compare --quick --include-poro3",
        "--compare --include-poro3 --quick",
        "--quick --compare --include-poro3",
        "--quick --include-poro3 --compare",
        "--include-poro3 --compare --quick",
        "--include-poro3 --quick --compare",
    ]
    for (const flags of perms3) {
        assert.equal(
            AiPresets.currentAiPreset(`${HELPER} ${flags}`),
            "compare_quick_poro3",
            `failed permutation: ${flags}`
        )
    }

    // 4-model standard compare
    assert.equal(AiPresets.currentAiPreset(`${HELPER} --compare`), "compare")

    // 5-model standard compare with Poro 3 (both orders)
    assert.equal(AiPresets.currentAiPreset(`${HELPER} --compare --include-poro3`), "compare5")
    assert.equal(AiPresets.currentAiPreset(`${HELPER} --include-poro3 --compare`), "compare5")
})

test("3. Old saved settings and single-model presets remain recognized unchanged", () => {
    assert.equal(AiPresets.currentAiPreset(""), "off")
    assert.equal(AiPresets.currentAiPreset("   "), "off")
    assert.equal(AiPresets.currentAiPreset(HELPER), "gemma")
    assert.equal(AiPresets.currentAiPreset(`${HELPER} --model gemma`), "gemma")
    assert.equal(AiPresets.currentAiPreset(`${HELPER} --model=gemma-4-E4B-it-Q4_K_M`), "gemma")
    assert.equal(AiPresets.currentAiPreset(`${HELPER} --model gemma12`), "gemma12")
    assert.equal(AiPresets.currentAiPreset(`${HELPER} --model=gemma-4-12b-it-Q5_K_M`), "gemma12")
    assert.equal(AiPresets.currentAiPreset(`${HELPER} --model poro`), "poro")
    assert.equal(AiPresets.currentAiPreset(`${HELPER} --model=Llama-Poro-2-8B-Instruct.i1-Q6_K`), "poro")
    assert.equal(AiPresets.currentAiPreset(`${HELPER} --model poro3`), "poro3")
    assert.equal(AiPresets.currentAiPreset(`${HELPER} --model=Poro-3-35B-A3B.i1-Q4_K_M`), "poro3")
    assert.equal(AiPresets.currentAiPreset(`${HELPER} --model qwen`), "qwen")
    assert.equal(AiPresets.currentAiPreset(`${HELPER} --model=Qwen3.5-9B-Q8_0`), "qwen")
    assert.equal(AiPresets.currentAiPreset(`${HELPER} --model "poro3"`), "poro3")
    assert.equal(AiPresets.currentAiPreset(`${HELPER} --model='gemma12'`), "gemma12")

    // Leading unquoted "~/" in executable path is supported
    assert.equal(AiPresets.currentAiPreset("~/.local/bin/tiny-dictate-cleanup"), "gemma")
    assert.equal(AiPresets.currentAiPreset("~/.local/bin/tiny-dictate-cleanup --compare"), "compare")
    assert.equal(AiPresets.currentAiPreset("~/.local/bin/tiny-dictate-cleanup --compare --quick"), "compare_quick")
    assert.equal(
        AiPresets.currentAiPreset("~/.local/bin/tiny-dictate-cleanup --include-poro3 --quick --compare"),
        "compare_quick_poro3"
    )
    assert.equal(AiPresets.currentAiPreset("~/.local/bin/tiny-dictate-cleanup --model poro3"), "poro3")
})

test("4. Duplicates, missing --compare, --quick+--model, extra flags, wrappers & shell syntax fall back to custom", () => {
    const customCases = [
        // Missing --compare
        `${HELPER} --quick`,
        `${HELPER} --include-poro3`,
        `${HELPER} --quick --include-poro3`,
        // Duplicates
        `${HELPER} --compare --compare`,
        `${HELPER} --compare --quick --quick`,
        `${HELPER} --compare --include-poro3 --include-poro3`,
        `${HELPER} --compare --quick --include-poro3 --compare`,
        // Forbidden --quick / --compare / --include-poro3 + --model combinations
        `${HELPER} --quick --model gemma`,
        `${HELPER} --model gemma --quick`,
        `${HELPER} --compare --model gemma`,
        `${HELPER} --compare --quick --model gemma12`,
        `${HELPER} --model poro3 --include-poro3`,
        // Extra / unknown flags or models
        `${HELPER} --compare --quick --verbose`,
        `${HELPER} --compare --timeout 60`,
        `${HELPER} --model unknown-model`,
        `${HELPER} --model gemma --extra`,
        // Wrappers, env assignments, wrong executable names
        `env ${HELPER} --compare --quick`,
        `python3 ${HELPER} --compare --quick`,
        `FOO=1 ${HELPER} --compare --quick`,
        `nice -n 10 ${HELPER} --compare`,
        `/usr/local/bin/my-tiny-dictate-cleanup --compare --quick`,
        `ollama run gemma3`,
        // Shell syntax (pipes, chains, redirects, substitution, comments, globs, unmatched quotes, invalid ~)
        `"~/.local/bin/tiny-dictate-cleanup" --compare`,
        `~other/.local/bin/tiny-dictate-cleanup --compare`,
        `/tmp/~/tiny-dictate-cleanup --compare`,
        `${HELPER} --model ~gemma`,
        `${HELPER} --compare --quick | tee out.md`,
        `${HELPER} --compare --quick && true`,
        `${HELPER} --compare --quick; echo hi`,
        `${HELPER} --compare --quick > /tmp/out.md`,
        `${HELPER} --compare --quick $(echo hi)`,
        `${HELPER} --compare --quick $EXTRA`,
        `${HELPER} --compare --quick # comment`,
        `${HELPER} --compare --quick\necho hi`,
        `${HELPER} --compare "--quick"`,
        `"${HELPER} --compare --quick`,
    ]
    for (const cmd of customCases) {
        assert.equal(AiPresets.currentAiPreset(cmd), "custom", `expected custom for: ${cmd}`)
    }
})

test("5. Both Poro 3 toggles preserve whichever comparison family is selected and survive settings reopen", () => {
    // Quick compare family: 2 <-> 3 models
    let savedCmd = AiPresets.aiHelperCommand("compare_quick", HELPER)
    assert.equal(AiPresets.currentAiPreset(savedCmd), "compare_quick")
    assert.equal(AiPresets.isQuickComparePreset(AiPresets.currentAiPreset(savedCmd)), true)
    assert.equal(AiPresets.isPoro3IncludedInCompare(AiPresets.currentAiPreset(savedCmd)), false)

    // Toggle Poro 3 ON while in Quick Compare -> compare_quick_poro3
    let nextPreset = AiPresets.presetWithPoro3(AiPresets.currentAiPreset(savedCmd), true)
    assert.equal(nextPreset, "compare_quick_poro3")
    savedCmd = AiPresets.aiHelperCommand(nextPreset, HELPER)
    assert.equal(savedCmd, `${HELPER} --compare --quick --include-poro3`)
    // Reopen settings (fresh evaluation from persisted ai_cleanup_command)
    assert.equal(AiPresets.currentAiPreset(savedCmd), "compare_quick_poro3")
    assert.equal(AiPresets.isQuickComparePreset(AiPresets.currentAiPreset(savedCmd)), true)
    assert.equal(AiPresets.isPoro3IncludedInCompare(AiPresets.currentAiPreset(savedCmd)), true)

    // Toggle Poro 3 OFF while in Quick Compare -> compare_quick
    nextPreset = AiPresets.presetWithPoro3(AiPresets.currentAiPreset(savedCmd), false)
    assert.equal(nextPreset, "compare_quick")
    savedCmd = AiPresets.aiHelperCommand(nextPreset, HELPER)
    assert.equal(savedCmd, `${HELPER} --compare --quick`)
    assert.equal(AiPresets.currentAiPreset(savedCmd), "compare_quick")

    // Standard compare family: 4 <-> 5 models
    savedCmd = AiPresets.aiHelperCommand("compare", HELPER)
    assert.equal(AiPresets.currentAiPreset(savedCmd), "compare")
    nextPreset = AiPresets.presetWithPoro3(AiPresets.currentAiPreset(savedCmd), true)
    assert.equal(nextPreset, "compare5")
    savedCmd = AiPresets.aiHelperCommand(nextPreset, HELPER)
    assert.equal(savedCmd, `${HELPER} --compare --include-poro3`)
    // Reopen settings
    assert.equal(AiPresets.currentAiPreset(savedCmd), "compare5")
    assert.equal(AiPresets.isStandardComparePreset(AiPresets.currentAiPreset(savedCmd)), true)
    assert.equal(AiPresets.isPoro3IncludedInCompare(AiPresets.currentAiPreset(savedCmd)), true)

    nextPreset = AiPresets.presetWithPoro3(AiPresets.currentAiPreset(savedCmd), false)
    assert.equal(nextPreset, "compare")
    savedCmd = AiPresets.aiHelperCommand(nextPreset, HELPER)
    assert.equal(savedCmd, `${HELPER} --compare`)
    assert.equal(AiPresets.currentAiPreset(savedCmd), "compare")

    // Reversed-order saved command still toggles cleanly inside its family
    const reversedQuick = `${HELPER} --include-poro3 --quick --compare`
    assert.equal(AiPresets.presetWithPoro3(AiPresets.currentAiPreset(reversedQuick), false), "compare_quick")

    // Non-compare presets return "" (never mutate single-model or custom commands)
    assert.equal(AiPresets.presetWithPoro3("gemma", true), "")
    assert.equal(AiPresets.presetWithPoro3("custom", true), "")
    assert.equal(AiPresets.presetWithPoro3("off", true), "")
})

test("6. Model label mapping & static QML wiring checks", () => {
    assert.equal(AiPresets.shortModelLabel("gemma-4-E4B-it-Q4_K_M"), "Gemma E4B")
    assert.equal(AiPresets.shortModelLabel("gemma-4-12b-it-Q5_K_M"), "Gemma 12B")
    assert.equal(AiPresets.shortModelLabel("Poro-3-35B-A3B.i1-Q4_K_M"), "Poro 3 35B")
    assert.equal(AiPresets.shortModelLabel("Llama-Poro-2-8B-Instruct.i1-Q6_K"), "Poro 2 8B")
    assert.equal(AiPresets.shortModelLabel("Qwen3.5-9B-Q8_0"), "Qwen 9B")
    assert.equal(AiPresets.modelPresetForLabel("gemma-4-E4B-it-Q4_K_M"), "gemma")
    assert.equal(AiPresets.modelPresetForLabel("gemma-4-12b-it-Q5_K_M"), "gemma12")
    assert.equal(AiPresets.modelPresetForLabel("Poro-3-35B-A3B.i1-Q4_K_M"), "poro3")

    const mainQml = fs.readFileSync(path.join(uiDir, "main.qml"), "utf8")
    const settingsQml = fs.readFileSync(path.join(uiDir, "SettingsView.qml"), "utf8")
    const fullQml = fs.readFileSync(path.join(uiDir, "FullRepresentation.qml"), "utf8")

    assert.ok(mainQml.includes('import "AiPresets.js" as AiPresets'))
    assert.ok(mainQml.includes("function toggleComparePoro3("))
    assert.ok(mainQml.includes("isComparison: isComparison"))
    assert.ok(settingsQml.includes("Quick Compare"))
    assert.ok(settingsQml.includes("Compare All"))
    assert.ok(settingsQml.includes("applet.toggleComparePoro3(checked)"))
    assert.ok(fullQml.includes("readonly property bool aiIsComparison:"))
    assert.ok(fullQml.includes("AI Comparison (1 ok"), "1-model partial comparison header must be present")
    assert.ok(!fullQml.includes("if (historyItem.aiWarnings.length > 0) {\n                                                return i18n(\"AI Comparison"))

    const attPanel = fs.readFileSync(path.join(uiDir, "AttachmentPanel.qml"), "utf8")
    assert.ok(attPanel.includes("QQC2.ButtonGroup"), "zoom buttons must use exclusive ButtonGroup")
    assert.ok(!attPanel.includes("Image.Stretch"), "zoom preview must not distort with Image.Stretch")
    assert.equal(
        (attPanel.match(/autoTransform:\s*true/g) || []).length,
        2,
        "both thumbnail and full preview Image in AttachmentPanel.qml must set autoTransform: true"
    )
})

function makeSolidPng(width, height) {
    const crcTable = new Uint32Array(256)
    for (let n = 0; n < 256; n++) {
        let c = n
        for (let k = 0; k < 8; k++) c = (c & 1) ? (0xedb88320 ^ (c >>> 1)) : (c >>> 1)
        crcTable[n] = c >>> 0
    }
    function crc32(buf) {
        let c = 0xffffffff
        for (let i = 0; i < buf.length; i++) c = crcTable[(c ^ buf[i]) & 0xff] ^ (c >>> 8)
        return (c ^ 0xffffffff) >>> 0
    }
    function chunk(type, data) {
        const len = Buffer.alloc(4)
        len.writeUInt32BE(data.length, 0)
        const tb = Buffer.from(type, "ascii")
        const crc = Buffer.alloc(4)
        crc.writeUInt32BE(crc32(Buffer.concat([tb, data])), 0)
        return Buffer.concat([len, tb, data, crc])
    }
    const ihdr = Buffer.alloc(13)
    ihdr.writeUInt32BE(width, 0)
    ihdr.writeUInt32BE(height, 4)
    ihdr[8] = 8 // bit depth
    ihdr[9] = 2 // RGB
    const rowLen = 1 + width * 3
    const raw = Buffer.alloc(rowLen * height)
    const idat = zlib.deflateSync(raw)
    return Buffer.concat([
        Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
        chunk("IHDR", ihdr),
        chunk("IDAT", idat),
        chunk("IEND", Buffer.alloc(0)),
    ])
}

test("7. AttachmentPanel 100%/200% zoom preserves exact aspect ratio and centering for narrow (200x900) and short (1200x60) images", () => {
    const qmltestrunner = "/usr/lib/qt6/bin/qmltestrunner"
    assert.ok(fs.existsSync(qmltestrunner), "expected Qt 6 qmltestrunner for real QML geometry verification")

    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "td-att-zoom-"))
    try {
        fs.writeFileSync(path.join(tmpDir, "narrow.png"), makeSolidPng(200, 900))
        fs.writeFileSync(path.join(tmpDir, "short.png"), makeSolidPng(1200, 60))

        const attPanelUrl = "file://" + path.join(uiDir, "AttachmentPanel.qml")
        const qmlTest = `import QtQuick
import QtQuick.Layouts
import QtTest

Item {
    id: root
    width: 460
    height: 700

    function i18n(str) {
        let out = String(str)
        for (let i = 1; i < arguments.length; i++) out = out.replace("%" + i, String(arguments[i]))
        return out
    }

    property var mockApplet: QtObject {
        function formatMmSs(s) { return "00:35" }
        function parseMmSs(t, f) { return f }
        function updateAttachment(e, id, p) {}
        function analyzeAttachment(e, id, f) {}
        function removeAttachment(e, id) {}
    }

    function findChild(obj, name) {
        if (!obj) return null
        if (obj.objectName === name) return obj
        const kids = obj.children || []
        for (let i = 0; i < kids.length; i++) {
            const hit = findChild(kids[i], name)
            if (hit) return hit
        }
        return null
    }

    TestCase {
        name: "AttachmentZoomGeometry"
        when: windowShown

        function runZoomCheck(filename, expectW, expectH) {
            const comp = Qt.createComponent(${JSON.stringify(attPanelUrl)})
            compare(comp.status, Component.Ready, comp.errorString())
            const att = {
                id: "att-" + filename,
                filename: filename,
                title: filename,
                timestamp_secs: 35,
                width: expectW,
                height: expectH,
                status: "analyzed",
                include_in_ai: true
            }
            const panel = comp.createObject(root, {
                applet: mockApplet,
                entryId: 1,
                attachmentsDir: ${JSON.stringify(tmpDir)},
                attachments: [att],
                width: 412
            })
            verify(panel !== null)
            panel.openEditor(att)
            wait(20)

            const flick = root.findChild(panel, "previewFlick")
            const content = root.findChild(panel, "previewContent")
            const img = root.findChild(panel, "previewImg")
            const btn100 = root.findChild(panel, "zoom100Btn")
            const btn200 = root.findChild(panel, "zoom200Btn")
            verify(flick !== null && content !== null && img !== null && btn100 !== null && btn200 !== null)

            // Match the exact 400x198 box dimensions
            flick.parent.Layout.preferredHeight = 198
            panel.width = 412
            wait(20)
            tryCompare(img, "status", Image.Ready, 3000)
            compare(img.implicitWidth, expectW)
            compare(img.implicitHeight, expectH)
            compare(img.autoTransform, true)

            // 100% zoom: exact implicit size, centered in content >= flick size
            btn100.clicked()
            wait(20)
            compare(panel.previewZoomMode, "100")
            compare(btn100.checked, true)
            compare(img.width, expectW)
            compare(img.height, expectH)
            verify(content.width >= flick.width)
            verify(content.height >= flick.height)
            compare(Math.round(img.x), Math.round((content.width - expectW) / 2))
            compare(Math.round(img.y), Math.round((content.height - expectH) / 2))

            // Clicking active 100% button again must NOT uncheck it (exclusive ButtonGroup)
            mouseClick(btn100)
            wait(20)
            compare(panel.previewZoomMode, "100")
            compare(btn100.checked, true)

            // 200% zoom: exact 2x implicit size, centered in content >= flick size
            btn200.clicked()
            wait(20)
            compare(panel.previewZoomMode, "200")
            compare(btn200.checked, true)
            compare(img.width, expectW * 2)
            compare(img.height, expectH * 2)
            verify(content.width >= flick.width)
            verify(content.height >= flick.height)
            compare(Math.round(img.x), Math.round((content.width - expectW * 2) / 2))
            compare(Math.round(img.y), Math.round((content.height - expectH * 2) / 2))

            panel.destroy()
            wait(10)
        }

        function test_narrow_200x900() {
            runZoomCheck("narrow.png", 200, 900)
        }

        function test_short_1200x60() {
            runZoomCheck("short.png", 1200, 60)
        }
    }
}
`
        const qmlPath = path.join(tmpDir, "tst_attachment_zoom.qml")
        fs.writeFileSync(qmlPath, qmlTest, "utf8")

        const out = execFileSync(qmltestrunner, ["-input", qmlPath], {
            env: {
                ...process.env,
                QT_QPA_PLATFORM: "offscreen",
                XDG_CONFIG_HOME: tmpDir,
                XDG_DATA_HOME: tmpDir,
            },
            encoding: "utf8",
            timeout: 20000,
        })
        assert.ok(out.includes("PASS   : qmltestrunner::AttachmentZoomGeometry::test_narrow_200x900()"), out)
        assert.ok(out.includes("PASS   : qmltestrunner::AttachmentZoomGeometry::test_short_1200x60()"), out)
    } finally {
        fs.rmSync(tmpDir, { recursive: true, force: true })
    }
})

console.log(`\nALL ${passed} AI PRESET TESTS PASSED!`)
