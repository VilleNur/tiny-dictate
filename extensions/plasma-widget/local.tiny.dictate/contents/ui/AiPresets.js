.pragma library

// Pure JS helpers for Plasma AI Cleanup presets and strict command recognition.
// Recognizes exact supported `tiny-dictate-cleanup` flag sets regardless of order,
// and treats duplicates, extra flags, wrappers, and other shell syntax conservatively as "custom".

const SHELL_META_RE = /[\r\n|;&<>$`(){}#\\*?!]/

function formatHelperExecutable(helperPath) {
    const raw = (helperPath === null || helperPath === undefined)
        ? ""
        : String(helperPath).trim()
    const helper = raw.length > 0 ? raw : "tiny-dictate-cleanup"
    if (/\s/.test(helper) && !/^'.*'$/.test(helper) && !/^".*"$/.test(helper)) {
        return "'" + helper.replace(/'/g, "'\\''") + "'"
    }
    return helper
}

function aiHelperCommand(preset, helperPath) {
    const helper = formatHelperExecutable(helperPath)
    if (preset === "compare_quick") return helper + " --compare --quick"
    if (preset === "compare_quick_poro3") return helper + " --compare --quick --include-poro3"
    if (preset === "compare") return helper + " --compare"
    if (preset === "compare5") return helper + " --compare --include-poro3"
    if (preset === "gemma") return helper
    if (preset === "qwen") return helper + " --model qwen"
    if (preset === "poro") return helper + " --model poro"
    if (preset === "gemma12") return helper + " --model gemma12"
    if (preset === "poro3") return helper + " --model poro3"
    return ""
}

// Tokenizes a simple shell-free command line into `{ text, quoted }` items.
// Returns null if shell metacharacters, unmatched quotes, or partial-token quotes appear.
function tokenizeSimpleCommand(cmd) {
    if (typeof cmd !== "string") return null
    const trimmed = cmd.trim()
    if (trimmed.length === 0) return []
    if (SHELL_META_RE.test(trimmed)) return null

    const tokens = []
    let i = 0
    const n = trimmed.length
    while (i < n) {
        while (i < n && (trimmed[i] === " " || trimmed[i] === "\t")) i += 1
        if (i >= n) break

        const ch = trimmed[i]
        if (ch === "'" || ch === '"') {
            const quote = ch
            i += 1
            let val = ""
            let closed = false
            while (i < n) {
                if (trimmed[i] === quote) {
                    closed = true
                    i += 1
                    break
                }
                val += trimmed[i]
                i += 1
            }
            if (!closed) return null
            // Reject concatenated quote fragments like `"foo"bar` conservatively as custom.
            if (i < n && trimmed[i] !== " " && trimmed[i] !== "\t") return null
            tokens.push({ text: val, quoted: true })
        } else {
            let val = ""
            while (i < n && trimmed[i] !== " " && trimmed[i] !== "\t") {
                if (trimmed[i] === "'" || trimmed[i] === '"') {
                    // Only allow `--model="val"` / `--model='val'` inline quoting on the value part.
                    if (val === "--model=") {
                        const quote = trimmed[i]
                        i += 1
                        let inner = ""
                        let closed = false
                        while (i < n) {
                            if (trimmed[i] === quote) {
                                closed = true
                                i += 1
                                break
                            }
                            inner += trimmed[i]
                            i += 1
                        }
                        if (!closed) return null
                        if (i < n && trimmed[i] !== " " && trimmed[i] !== "\t") return null
                        val += inner
                        break
                    }
                    return null
                }
                val += trimmed[i]
                i += 1
            }
            tokens.push({ text: val, quoted: false })
        }
    }
    return tokens
}

function isHelperExecutableToken(tok) {
    if (!tok || typeof tok.text !== "string") return false
    const exe = tok.text
    if (exe.length === 0 || exe.indexOf("=") !== -1) return false
    if (exe.indexOf("~") !== -1) {
        // Allow a single leading unquoted "~/" prefix only (never quoted, "~user/", or mid-path "~").
        if (tok.quoted || !exe.startsWith("~/") || exe.indexOf("~", 1) !== -1) {
            return false
        }
    }
    return exe === "tiny-dictate-cleanup" || exe.endsWith("/tiny-dictate-cleanup")
}

function modelPresetFromValue(rawVal) {
    if (typeof rawVal !== "string") return ""
    const low = rawVal.trim().toLowerCase()
    if (low === "gemma" || low === "gemma-4-e4b-it-q4_k_m") return "gemma"
    if (low === "qwen" || low === "qwen3.5-9b-q8_0") return "qwen"
    if (low === "poro3" || low === "poro-3-35b-a3b.i1-q4_k_m") return "poro3"
    if (low === "poro" || low === "llama-poro-2-8b-instruct.i1-q6_k") return "poro"
    if (low === "gemma12" || low === "gemma-4-12b-it-q5_k_m") return "gemma12"
    return ""
}

function currentAiPreset(command) {
    const raw = (command === null || command === undefined) ? "" : String(command).trim()
    if (raw.length === 0) return "off"

    const tokens = tokenizeSimpleCommand(raw)
    if (!tokens || tokens.length === 0) return "custom"
    if (!isHelperExecutableToken(tokens[0])) return "custom"

    const args = tokens.slice(1)
    for (let i = 0; i < args.length; i++) {
        if (args[i].text.indexOf("~") !== -1) return "custom"
    }
    if (args.length === 0) return "gemma"

    // Compare family: exact flag sets {--compare}, {--compare, --quick},
    // {--compare, --include-poro3}, or {--compare, --quick, --include-poro3},
    // in any order, with zero duplicates and zero extra/quoted flags.
    let seenCompare = 0
    let seenQuick = 0
    let seenPoro3 = 0
    let allCompareFlags = true
    for (let i = 0; i < args.length; i++) {
        const arg = args[i]
        if (arg.quoted) {
            allCompareFlags = false
            break
        }
        if (arg.text === "--compare") seenCompare += 1
        else if (arg.text === "--quick") seenQuick += 1
        else if (arg.text === "--include-poro3") seenPoro3 += 1
        else {
            allCompareFlags = false
            break
        }
    }
    if (allCompareFlags) {
        if (seenCompare !== 1 || seenQuick > 1 || seenPoro3 > 1) return "custom"
        if (seenQuick === 1 && seenPoro3 === 1) return "compare_quick_poro3"
        if (seenQuick === 1) return "compare_quick"
        if (seenPoro3 === 1) return "compare5"
        return "compare"
    }

    // Single-model family: strictly `--model <val>` or `--model=<val>` with no other flags.
    let modelVal = null
    if (args.length === 2 && !args[0].quoted && args[0].text === "--model") {
        modelVal = args[1].text
    } else if (args.length === 1 && !args[0].quoted && args[0].text.indexOf("--model=") === 0) {
        modelVal = args[0].text.slice(8)
    }
    if (modelVal !== null) {
        const matched = modelPresetFromValue(modelVal)
        return matched.length > 0 ? matched : "custom"
    }

    return "custom"
}

function isQuickComparePreset(preset) {
    return preset === "compare_quick" || preset === "compare_quick_poro3"
}

function isStandardComparePreset(preset) {
    return preset === "compare" || preset === "compare5"
}

function isComparePreset(preset) {
    return isQuickComparePreset(preset) || isStandardComparePreset(preset)
}

function isPoro3IncludedInCompare(preset) {
    return preset === "compare5" || preset === "compare_quick_poro3"
}

function presetWithPoro3(currentPreset, includePoro3) {
    if (isQuickComparePreset(currentPreset)) {
        return includePoro3 ? "compare_quick_poro3" : "compare_quick"
    }
    if (isStandardComparePreset(currentPreset)) {
        return includePoro3 ? "compare5" : "compare"
    }
    return ""
}

function shortModelLabel(label) {
    if (!label) return "Cleaned"
    const low = String(label).trim().toLowerCase()
    if (low === "gemma-4-12b-it-q5_k_m" || low === "gemma12" || low.indexOf("gemma-4-12b") >= 0 || low.indexOf("gemma 4 12b") >= 0 || low.indexOf("gemma 12b") >= 0) {
        return "Gemma 12B"
    }
    if (low === "gemma-4-e4b-it-q4_k_m" || low === "gemma" || low.indexOf("gemma-4-e4b") >= 0 || low.indexOf("gemma 4 e4b") >= 0 || low.indexOf("gemma e4b") >= 0) {
        return "Gemma E4B"
    }
    if (low === "poro-3-35b-a3b.i1-q4_k_m" || low === "poro3" || low.indexOf("poro-3") >= 0 || low.indexOf("poro 3") >= 0 || low.indexOf("poro3") >= 0) {
        return "Poro 3 35B"
    }
    if (low === "llama-poro-2-8b-instruct.i1-q6_k" || low === "poro" || low.indexOf("poro-2") >= 0 || low.indexOf("poro 2") >= 0 || low.indexOf("poro") >= 0) {
        return "Poro 2 8B"
    }
    if (low === "qwen3.5-9b-q8_0" || low === "qwen" || low.indexOf("qwen") >= 0) {
        return "Qwen 9B"
    }
    return String(label)
}

function modelPresetForLabel(label) {
    if (!label) return ""
    const low = String(label).trim().toLowerCase()
    if (low === "gemma-4-12b-it-q5_k_m" || low === "gemma12" || low.indexOf("gemma-4-12b") >= 0 || low.indexOf("gemma 4 12b") >= 0 || low.indexOf("gemma 12b") >= 0) {
        return "gemma12"
    }
    if (low === "gemma-4-e4b-it-q4_k_m" || low === "gemma" || low.indexOf("gemma-4-e4b") >= 0 || low.indexOf("gemma 4 e4b") >= 0 || low.indexOf("gemma e4b") >= 0) {
        return "gemma"
    }
    if (low === "poro-3-35b-a3b.i1-q4_k_m" || low === "poro3" || low.indexOf("poro-3") >= 0 || low.indexOf("poro 3") >= 0 || low.indexOf("poro3") >= 0) {
        return "poro3"
    }
    if (low === "llama-poro-2-8b-instruct.i1-q6_k" || low === "poro" || low.indexOf("poro-2") >= 0 || low.indexOf("poro 2") >= 0 || low.indexOf("poro") >= 0) {
        return "poro"
    }
    if (low === "qwen3.5-9b-q8_0" || low === "qwen" || low.indexOf("qwen") >= 0) {
        return "qwen"
    }
    return ""
}
