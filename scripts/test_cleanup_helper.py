#!/usr/bin/env python3
"""Offline regression tests for scripts/tiny-dictate-cleanup using a mock localhost router."""
import http.server
import importlib.machinery
import importlib.util
import json
import os
import shlex
import subprocess
import sys
import tempfile
import threading
import unittest
from pathlib import Path

HELPER = Path(__file__).resolve().parent / "tiny-dictate-cleanup"
AI_PRESETS_JS = (
    Path(__file__).resolve().parent.parent
    / "extensions/plasma-widget/local.tiny.dictate/contents/ui/AiPresets.js"
)


ALL_MOCK_MODELS = [
    "gemma-4-E4B-it-Q4_K_M",
    "Qwen3.5-9B-Q8_0",
    "Llama-Poro-2-8B-Instruct.i1-Q6_K",
    "gemma-4-12b-it-Q5_K_M",
    "Poro-3-35B-A3B.i1-Q4_K_M",
]


class MockRouterState:
    def __init__(self):
        self.available_models = list(ALL_MOCK_MODELS)
        self.fail_model = None
        self.corrupt_markers = False
        self.truncate_output = False
        self.calls = []
        self.auth_headers = []


class MockRouterHandler(http.server.BaseHTTPRequestHandler):
    state: MockRouterState = MockRouterState()

    def log_message(self, format, *args):
        pass

    def _send_json(self, code, obj):
        body = json.dumps(obj).encode("utf-8")
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        self.state.auth_headers.append(self.headers.get("Authorization"))
        if self.path == "/v1/models":
            self._send_json(
                200,
                {"data": [{"id": m} for m in self.state.available_models]},
            )
            return
        self._send_json(404, {"error": "not found"})

    def do_POST(self):
        self.state.auth_headers.append(self.headers.get("Authorization"))
        length = int(self.headers.get("Content-Length", "0"))
        body = json.loads(self.rfile.read(length).decode("utf-8"))
        if self.path == "/tokenize":
            # 1 token per word for deterministic chunking tests
            toks = body.get("content", "").split()
            self._send_json(200, {"tokens": list(range(len(toks)))})
            return
        if self.path == "/v1/chat/completions":
            model = body["model"]
            user_msg = body["messages"][-1]["content"]
            self.state.calls.append((model, user_msg))
            if self.state.fail_model == model:
                self._send_json(500, {"error": "simulated model failure"})
                return
            if user_msg.startswith("=== VISUAL MATERIAL EVIDENCE ==="):
                out = (
                    "# Meeting Summary\n\n"
                    "## Summary\nCombined visual summary.\n\n"
                    "## Important Figures and Dates\n"
                    "| Item | Value | Source |\n|---|---|\n"
                    "| Sales | 112 000 € | Attachment 1 [00:35] |\n\n"
                    "## Open Questions\nNone confirmed."
                )
            elif user_msg.startswith("Meeting text:\n") or user_msg.startswith("Kokousteksti:\n"):
                out = "**Summary**\n- Sovittiin aikataulusta.\n\n**Action Items**\n- Tarkista hinta."
            elif "Transcript:\n" in user_msg:
                raw = user_msg.split("Transcript:\n", 1)[1]
                if self.state.corrupt_markers:
                    out = raw.replace("**Aino:**", "**Renamed:**")
                elif self.state.truncate_output:
                    out = "Too short."
                else:
                    if "12b" in model.lower():
                        tag = "[G12]"
                    elif "gemma" in model.lower():
                        tag = "[G4]"
                    elif "poro-3" in model.lower():
                        tag = "[P3]"
                    elif "poro" in model.lower():
                        tag = "[P2]"
                    else:
                        tag = "[Q]"
                    out = raw.replace("tampereella", f"Tampereella {tag}")
            else:
                out = "Terveisiä Helsingistä."
            self._send_json(
                200,
                {
                    "choices": [
                        {
                            "finish_reason": "stop",
                            "message": {"content": out},
                        }
                    ]
                },
            )
            return
        self._send_json(404, {"error": "not found"})


class CleanupHelperTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.state = MockRouterState()
        MockRouterHandler.state = cls.state
        cls.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), MockRouterHandler)
        cls.port = cls.server.server_address[1]
        cls.thread = threading.Thread(target=cls.server.serve_forever, daemon=True)
        cls.thread.start()

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()

    def setUp(self):
        self.state.available_models = list(ALL_MOCK_MODELS)
        self.state.fail_model = None
        self.state.corrupt_markers = False
        self.state.truncate_output = False
        self.state.calls.clear()
        self.state.auth_headers.clear()

    def run_helper(self, args, stdin_text, extra_env=None, include_key_override=False):
        env = os.environ.copy()
        env["TINY_DICTATE_LOCAL_AI_URL"] = f"http://127.0.0.1:{self.port}"
        env["TINY_DICTATE_SKIP_SYSTEMCTL"] = "1"
        if include_key_override:
            env["TINY_DICTATE_LOCAL_AI_KEY_FILE"] = "/nonexistent-test-key"
        else:
            env.pop("TINY_DICTATE_LOCAL_AI_KEY_FILE", None)
        if extra_env:
            env.update(extra_env)
        return subprocess.run(
            [sys.executable, str(HELPER), *args],
            input=stdin_text.encode("utf-8"),
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            env=env,
            timeout=15,
        )

    def test_four_model_compare_and_env_header_bytes(self):
        header = "MODIFIED DEFAULT PROMPT V2\n\nTranscript:\n"
        transcript = "**Aino:** tavataan tampereella\n\n> ★ [00:15] Muistio\n\n**Bob:** ok"
        res = self.run_helper(
            ["--compare"],
            header + transcript,
            {
                "TINY_DICTATE_PROMPT_MODE": "default",
                "TINY_DICTATE_HEADER_BYTES": str(len(header.encode("utf-8"))),
            },
        )
        self.assertEqual(res.returncode, 0, res.stderr.decode())
        out = res.stdout.decode("utf-8")
        self.assertIn("# gemma-4-E4B-it-Q4_K_M (", out)
        self.assertIn("# Qwen3.5-9B-Q8_0 (", out)
        self.assertIn("# Llama-Poro-2-8B-Instruct.i1-Q6_K (", out)
        self.assertIn("# gemma-4-12b-it-Q5_K_M (", out)
        self.assertNotIn("# Poro-3-35B-A3B.i1-Q4_K_M (", out)
        self.assertIn("Tampereella [G4]", out)
        self.assertIn("Tampereella [Q]", out)
        self.assertIn("Tampereella [P2]", out)
        self.assertIn("Tampereella [G12]", out)
        self.assertEqual(out.count("**Summary**"), 4)
        self.assertEqual(out.count("> ★ [00:15] Muistio"), 4)

    def test_five_model_compare_with_include_poro3(self):
        header = "MODIFIED DEFAULT PROMPT V2\n\nTranscript:\n"
        transcript = "**Aino:** tavataan tampereella\n\n> ★ [00:15] Muistio\n\n**Bob:** ok"
        res = self.run_helper(
            ["--compare", "--include-poro3"],
            header + transcript,
            {
                "TINY_DICTATE_PROMPT_MODE": "default",
                "TINY_DICTATE_HEADER_BYTES": str(len(header.encode("utf-8"))),
            },
        )
        self.assertEqual(res.returncode, 0, res.stderr.decode())
        out = res.stdout.decode("utf-8")
        self.assertIn("# gemma-4-E4B-it-Q4_K_M (", out)
        self.assertIn("# Qwen3.5-9B-Q8_0 (", out)
        self.assertIn("# Llama-Poro-2-8B-Instruct.i1-Q6_K (", out)
        self.assertIn("# gemma-4-12b-it-Q5_K_M (", out)
        self.assertIn("# Poro-3-35B-A3B.i1-Q4_K_M (", out)
        self.assertIn("Tampereella [P2]", out)
        self.assertIn("Tampereella [P3]", out)
        self.assertEqual(out.count("**Summary**"), 5)

    def test_include_poro3_without_compare_errors_cleanly(self):
        res = self.run_helper(["--include-poro3"], "H:\ntavataan tampereella")
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("--include-poro3", res.stderr.decode())

    def test_quick_compare_two_and_three_models_in_order(self):
        header = "MODIFIED DEFAULT PROMPT V2\n\nTranscript:\n"
        transcript = "**Aino:** tavataan tampereella\n\n> ★ [00:15] Muistio\n\n**Bob:** ok"
        env = {
            "TINY_DICTATE_PROMPT_MODE": "default",
            "TINY_DICTATE_HEADER_BYTES": str(len(header.encode("utf-8"))),
        }

        # 2-model Quick Compare: Gemma E4B -> Gemma 12B
        res2 = self.run_helper(["--compare", "--quick"], header + transcript, env)
        self.assertEqual(res2.returncode, 0, res2.stderr.decode())
        out2 = res2.stdout.decode("utf-8")
        idx_g4 = out2.find("# gemma-4-E4B-it-Q4_K_M (")
        idx_g12 = out2.find("# gemma-4-12b-it-Q5_K_M (")
        self.assertGreaterEqual(idx_g4, 0)
        self.assertGreater(idx_g12, idx_g4)
        self.assertNotIn("# Qwen3.5-9B-Q8_0 (", out2)
        self.assertNotIn("# Llama-Poro-2-8B-Instruct.i1-Q6_K (", out2)
        self.assertNotIn("# Poro-3-35B-A3B.i1-Q4_K_M (", out2)
        self.assertEqual(out2.count("**Summary**"), 2)

        # 3-model Quick Compare with Poro 3: Gemma E4B -> Gemma 12B -> Poro 3 35B
        res3 = self.run_helper(
            ["--compare", "--quick", "--include-poro3"], header + transcript, env
        )
        self.assertEqual(res3.returncode, 0, res3.stderr.decode())
        out3 = res3.stdout.decode("utf-8")
        idx3_g4 = out3.find("# gemma-4-E4B-it-Q4_K_M (")
        idx3_g12 = out3.find("# gemma-4-12b-it-Q5_K_M (")
        idx3_p3 = out3.find("# Poro-3-35B-A3B.i1-Q4_K_M (")
        self.assertGreaterEqual(idx3_g4, 0)
        self.assertGreater(idx3_g12, idx3_g4)
        self.assertGreater(idx3_p3, idx3_g12)
        self.assertNotIn("# Qwen3.5-9B-Q8_0 (", out3)
        self.assertNotIn("# Llama-Poro-2-8B-Instruct.i1-Q6_K (", out3)
        self.assertEqual(out3.count("**Summary**"), 3)

    def test_quick_without_compare_errors_cleanly(self):
        for bad_args in (
            ["--quick"],
            ["--quick", "--include-poro3"],
            ["--quick", "--model", "gemma"],
        ):
            res = self.run_helper(bad_args, "H:\ntavataan tampereella")
            self.assertNotEqual(res.returncode, 0, f"expected failure for {bad_args}")
            self.assertIn("--quick", res.stderr.decode())

    def test_quick_compare_partial_failure_returns_one_model_and_warning(self):
        self.state.fail_model = "gemma-4-12b-it-Q5_K_M"
        header = "H:\n"
        transcript = "tavataan tampereella"
        res = self.run_helper(
            ["--compare", "--quick"],
            header + transcript,
            {
                "TINY_DICTATE_PROMPT_MODE": "default",
                "TINY_DICTATE_HEADER_BYTES": str(len(header.encode("utf-8"))),
            },
        )
        self.assertEqual(res.returncode, 0, res.stderr.decode())
        out = res.stdout.decode("utf-8")
        self.assertIn("# gemma-4-E4B-it-Q4_K_M (", out)
        self.assertNotIn("# gemma-4-12b-it-Q5_K_M (", out)
        self.assertIn("> Comparison incomplete. gemma-4-12b-it-Q5_K_M:", out)

    def test_all_ai_presets_commands_parse_cleanly_in_reference_helper(self):
        # Load reference helper module directly to run its exact argument parser + validator.
        loader = importlib.machinery.SourceFileLoader("tiny_dictate_cleanup_ref", str(HELPER))
        spec = importlib.util.spec_from_loader(loader.name, loader)
        mod = importlib.util.module_from_spec(spec)
        loader.exec_module(mod)
        parser = mod.build_arg_parser()

        # Generate every preset command from the actual widget AiPresets.js source via Node.
        js_code = (
            "const fs = require('fs');"
            f"const src = fs.readFileSync({json.dumps(str(AI_PRESETS_JS))}, 'utf8')"
            ".replace(/^\\.pragma library\\r?\\n/, '');"
            "const api = new Function(src + '\\nreturn { aiHelperCommand };')();"
            "const presets = ['compare_quick','compare_quick_poro3','compare','compare5','gemma','gemma12','poro','poro3','qwen'];"
            "const out = {};"
            "for (const p of presets) out[p] = api.aiHelperCommand(p, '/opt/bin/tiny-dictate-cleanup');"
            "console.log(JSON.stringify(out));"
        )
        node_res = subprocess.run(
            ["node", "-e", js_code],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            check=True,
            timeout=10,
        )
        commands = json.loads(node_res.stdout.decode("utf-8"))
        self.assertEqual(len(commands), 9)
        for preset, cmd in commands.items():
            tokens = shlex.split(cmd)
            self.assertEqual(tokens[0], "/opt/bin/tiny-dictate-cleanup", f"preset={preset}")
            parsed = parser.parse_args(tokens[1:])
            mod.validate_args(parsed)
            if preset == "compare_quick":
                self.assertTrue(parsed.compare and parsed.quick and not parsed.include_poro3)
            elif preset == "compare_quick_poro3":
                self.assertTrue(parsed.compare and parsed.quick and parsed.include_poro3)
            elif preset == "compare":
                self.assertTrue(parsed.compare and not parsed.quick and not parsed.include_poro3)
            elif preset == "compare5":
                self.assertTrue(parsed.compare and not parsed.quick and parsed.include_poro3)
            else:
                self.assertFalse(parsed.compare)
                self.assertFalse(parsed.quick)
                self.assertFalse(parsed.include_poro3)
                self.assertEqual(parsed.model, preset)

    def test_individual_poro2_poro3_and_gemma12_flags(self):
        header = "H:\n"
        transcript = "tavataan tampereella"
        env = {
            "TINY_DICTATE_PROMPT_MODE": "default",
            "TINY_DICTATE_HEADER_BYTES": str(len(header.encode("utf-8"))),
        }
        res_poro = self.run_helper(["--model", "poro"], header + transcript, env)
        self.assertEqual(res_poro.returncode, 0, res_poro.stderr.decode())
        self.assertIn("Tampereella [P2]", res_poro.stdout.decode("utf-8"))

        res_poro3 = self.run_helper(["--model", "poro3"], header + transcript, env)
        self.assertEqual(res_poro3.returncode, 0, res_poro3.stderr.decode())
        self.assertIn("Tampereella [P3]", res_poro3.stdout.decode("utf-8"))

        res_g12 = self.run_helper(["--model", "gemma12"], header + transcript, env)
        self.assertEqual(res_g12.returncode, 0, res_g12.stderr.decode())
        self.assertIn("Tampereella [G12]", res_g12.stdout.decode("utf-8"))

    def test_missing_poro3_in_compare_and_single_mode(self):
        self.state.available_models = [
            m for m in ALL_MOCK_MODELS if m != "Poro-3-35B-A3B.i1-Q4_K_M"
        ]
        header = "H:\n"
        transcript = "tavataan tampereella"
        env = {
            "TINY_DICTATE_PROMPT_MODE": "default",
            "TINY_DICTATE_HEADER_BYTES": str(len(header.encode("utf-8"))),
        }
        res_cmp = self.run_helper(["--compare", "--include-poro3"], header + transcript, env)
        self.assertEqual(res_cmp.returncode, 0, res_cmp.stderr.decode())
        out = res_cmp.stdout.decode("utf-8")
        self.assertIn("# Llama-Poro-2-8B-Instruct.i1-Q6_K (", out)
        self.assertNotIn("# Poro-3-35B-A3B.i1-Q4_K_M (", out)
        self.assertIn("> Comparison incomplete. Poro-3-35B-A3B.i1-Q4_K_M:", out)

        res_single = self.run_helper(["--model", "poro3"], header + transcript, env)
        self.assertNotEqual(res_single.returncode, 0)
        self.assertIn("Poro-3-35B-A3B.i1-Q4_K_M", res_single.stderr.decode())

    def test_never_sends_default_api_key_to_non_default_port(self):
        header = "H:\n"
        transcript = "tavataan tampereella"
        res = self.run_helper(
            ["--model", "gemma"],
            header + transcript,
            {
                "TINY_DICTATE_PROMPT_MODE": "default",
                "TINY_DICTATE_HEADER_BYTES": str(len(header.encode("utf-8"))),
            },
            include_key_override=False,
        )
        self.assertEqual(res.returncode, 0, res.stderr.decode())
        self.assertTrue(all(h is None for h in self.state.auth_headers))

    def test_compare_partial_failure_still_returns_working_models(self):
        self.state.fail_model = "Qwen3.5-9B-Q8_0"
        header = "Custom header\n"
        transcript = "tavataan tampereella"
        res = self.run_helper(
            ["--compare"],
            header + transcript,
            {
                "TINY_DICTATE_PROMPT_MODE": "default",
                "TINY_DICTATE_HEADER_BYTES": str(len(header.encode("utf-8"))),
            },
        )
        self.assertEqual(res.returncode, 0, res.stderr.decode())
        out = res.stdout.decode("utf-8")
        self.assertIn("# gemma-4-E4B-it-Q4_K_M (", out)
        self.assertIn("# Llama-Poro-2-8B-Instruct.i1-Q6_K (", out)
        self.assertIn("# gemma-4-12b-it-Q5_K_M (", out)
        self.assertIn("> Comparison incomplete. Qwen3.5-9B-Q8_0:", out)

    def test_rejects_corrupted_speaker_marker(self):
        self.state.corrupt_markers = True
        header = "H:\n"
        transcript = "**Aino:** hei"
        res = self.run_helper(
            [],
            header + transcript,
            {
                "TINY_DICTATE_PROMPT_MODE": "default",
                "TINY_DICTATE_HEADER_BYTES": str(len(header.encode("utf-8"))),
            },
        )
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("changed a speaker label or bookmark", res.stderr.decode())

    def test_custom_prompt_runs_single_pass(self):
        res = self.run_helper(
            [],
            "Fix punctuation only:\nterveisiä helsingistä",
            {"TINY_DICTATE_PROMPT_MODE": "custom"},
        )
        self.assertEqual(res.returncode, 0, res.stderr.decode())
        self.assertEqual(res.stdout.decode("utf-8").strip(), "Terveisiä Helsingistä.")

    def test_empty_default_transcript_errors_cleanly(self):
        header = (
            "Clean up the following raw speech-to-text transcript.\n"
            "- Preserve the original language(s) (do not translate unless asked).\n"
            "- Fix speech recognition typos, punctuation, capitalization, and paragraphing while keeping the exact meaning.\n"
            "- Keep any speaker labels (**Name:**) and highlighted bookmarks (> ★ ...) intact.\n"
            "- If this is a multi-speaker meeting or long note, add a brief **Summary** and **Action Items** section at the top.\n\n"
            "Transcript:\n"
        )
        res = self.run_helper([], header)
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("Empty transcript", res.stderr.decode())

    def test_visual_evidence_v1_single_compare_and_attachment_only(self):
        snap = {
            "schema_version": 1,
            "attachments": [
                {
                    "index": 1,
                    "id": "att-001",
                    "timestamp_mmss": "00:35",
                    "title": "Sales slide",
                    "summary": "Actual sales 112 000 €",
                    "extracted_text": "Actual: 112 000 €",
                }
            ],
        }
        with tempfile.NamedTemporaryFile(mode="w", suffix=".json", delete=False, encoding="utf-8") as tf:
            ev_path = Path(tf.name)
            os.chmod(ev_path, 0o600)
            json.dump(snap, tf)
        try:
            header = "MODIFIED DEFAULT PROMPT\n\nTranscript:\n"
            env = {
                "TINY_DICTATE_PROMPT_MODE": "default",
                "TINY_DICTATE_HEADER_BYTES": str(len(header.encode("utf-8"))),
                "TINY_DICTATE_VISUAL_EVIDENCE_FILE": str(ev_path),
                "TINY_DICTATE_VISUAL_EVIDENCE_VERSION": "1",
            }
            # 1. Single-model v1
            res1 = self.run_helper(["--model", "gemma"], header + "**Aino:** tavataan tampereella", env)
            self.assertEqual(res1.returncode, 0, res1.stderr.decode())
            out1 = res1.stdout.decode("utf-8")
            self.assertIn("# Meeting Summary", out1)
            self.assertIn("\n\n---\n\n## Cleaned Transcript\n\n", out1)
            self.assertIn("Tampereella [G4]", out1)

            # 2. Compare v1 uses *** inner divider
            res2 = self.run_helper(["--compare"], header + "**Aino:** tavataan tampereella", env)
            self.assertEqual(res2.returncode, 0, res2.stderr.decode())
            out2 = res2.stdout.decode("utf-8")
            self.assertEqual(out2.count("\n\n***\n\n## Cleaned Transcript\n\n"), 4)

            # 3. Attachment-only meeting (empty speech, nonempty header) succeeds!
            res3 = self.run_helper(["--model", "gemma"], header, env)
            self.assertEqual(res3.returncode, 0, res3.stderr.decode())
            out3 = res3.stdout.decode("utf-8")
            self.assertTrue(out3.strip().startswith("# Meeting Summary"))
            self.assertTrue(out3.strip().endswith("\n\n---\n\n## Cleaned Transcript"))

            # 4. Rejects non-0600 permissions and custom prompt mode
            os.chmod(ev_path, 0o644)
            bad_perm = self.run_helper(["--model", "gemma"], header + "hi", env)
            self.assertNotEqual(bad_perm.returncode, 0)
            self.assertIn("0600", bad_perm.stderr.decode())
            os.chmod(ev_path, 0o600)
            bad_custom = self.run_helper(
                ["--model", "gemma"],
                "Custom prompt",
                {
                    "TINY_DICTATE_PROMPT_MODE": "custom",
                    "TINY_DICTATE_VISUAL_EVIDENCE_FILE": str(ev_path),
                    "TINY_DICTATE_VISUAL_EVIDENCE_VERSION": "1",
                },
            )
            self.assertNotEqual(bad_custom.returncode, 0)
        finally:
            ev_path.unlink(missing_ok=True)


if __name__ == "__main__":
    unittest.main()
