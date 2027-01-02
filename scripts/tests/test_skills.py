"""Exercise the read-only guide verifier with synthetic failures."""
import json
import subprocess
import sys
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from scripts import check_skills as check


class GuideTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.skill = self.root / ".agents/skills/embedded-example/SKILL.md"
        self.skill.parent.mkdir(parents=True)
        self.skill.write_text("---\nname: embedded-example\ndescription: Compare budgets.\n---\n\n# Demo\n")
        self.index = self.root / "AGENTS.md"
        self.index.write_text("| Task | Guide | Required checks |\n| --- | --- | --- |\n"
                              "| Task | [demo](.agents/skills/embedded-example/SKILL.md) | reject conflict |\n")
        self.approved = {"embedded-example"}

    def inventory(self):
        return check.inventory(self.root, self.approved)[0]

    def test_freertos_build_inputs_are_locked(self):
        base = "devices/runtimes/freertos/"
        names = ("Cargo.toml", "README.md", "src/lib.rs", "src/verify.rs", "verify.rs", "moteframe_freertos.h")
        self.assertEqual({path for path in check.RESOURCES if path.startswith(base)}, {base + n for n in names})
        base = "devices/runtimes/freertos-runtime/"
        self.assertEqual({path for path in check.RESOURCES if path.startswith(base)},
                         {base + n for n in ("Cargo.toml", "README.md", "src/lib.rs")})
        base = "scripts/probes/freertos-task/"
        self.assertEqual({path for path in check.RESOURCES if path.startswith(base)},
                         {base + n for n in ("Cargo.lock", "build.rs", "main.rs", "policy.c", "FreeRTOSConfig.h")})
        self.assertIn("scripts/runtime_probe.py", check.RESOURCES)
        self.assertIn("scripts/probes/migration-tasks.json", check.RESOURCES)
        for name in ("Cargo.toml", "Cargo.lock", "build.rs", "check.py", "check_faults.py"):
            self.assertIn("devices/firmware/mh1902t-bringup/" + name, check.RESOURCES)

    def test_uart_irq_build_inputs_are_locked(self):
        for base, names in (("devices/runtimes/mh1902t-uart-irq/", ("Cargo.toml", "README.md", "src/lib.rs")),
                            ("scripts/probes/uart-irq/", ("Cargo.lock", "build.rs", "main.rs", "layout.rs",
                                                      "layout.lock", "peripherals.rs", "qspi.rs", "nor.rs",
                                                      "ota.lock", "ota.rs", "ota_arm.rs", "ota_host.rs", "ota_port.rs"))):
            self.assertEqual({path for path in check.RESOURCES if path.startswith(base)}, {base+n for n in names})
        self.assertIn("scripts/uart_probe.py", check.RESOURCES)
        self.assertIn("scripts/mh1902t_layout.py", check.RESOURCES)
        self.assertIn("scripts/layout_probe.py", check.RESOURCES)
        self.assertIn("scripts/ota_probe.py", check.RESOURCES)
        self.assertIn("scripts/boot_probe.py", check.RESOURCES)
        for script in ("sram_probe", "sram_cases", "sram_image"):
            self.assertIn(f"scripts/{script}.py", check.RESOURCES)
        self.assertEqual({path for path in check.RESOURCES if path.startswith("scripts/probes/sram/")},
                         {"scripts/probes/sram/" + name for name in (
                             "Cargo.lock", "build.rs", "main.rs", "diagnostic.rs", "exercise.rs", "sram.x")})
        self.assertEqual({path for path in check.RESOURCES if path.startswith("scripts/probes/boot/")},
                         {"scripts/probes/boot/" + name for name in (
                             "boot.lock", "build.rs", "loader.rs", "fixture.rs", "exercise.rs", "nor.rs")})
        self.assertIn("scripts/probes/migration-uart.json", check.RESOURCES)
        self.assertIn("scripts/probes/migration-pins.json", check.RESOURCES)
        self.assertIn("scripts/probes/migration-exti.json", check.RESOURCES)

    def test_only_visible_guide_entries_count(self):
        entry = self.index.read_text().strip()
        for hidden in (entry.splitlines()[-1].split("|")[2].strip(), f"`{entry}`", f"<!-- {entry} -->", f"```md\n{entry}\n```", "[demo][missing]"):
            self.index.write_text(hidden)
            with self.assertRaises(ValueError):
                self.inventory()

    def test_fences_and_comments_cannot_hide_an_index(self):
        table = self.index.read_text()
        for opener, closer in (("```md", ""), ("<!--", ""), ("~~~~", "~~~~"),
                               ("````text", "````"), ("````", "```"), ("~~~", "```"),
                               ("  ~~~~md", "~~~~~~"), ("<!-- hidden", "-->")):
            with self.subTest(opener=opener, closer=closer), self.assertRaises(ValueError):
                self.index.write_text(f"{opener}\n{table}{closer}\n")
                self.inventory()
        self.index.write_text("~~~~text\n<!--\n~~~\n~~~~~\n<!-- hidden -->\n" + table)
        self.inventory()

    def test_literal_comments_and_formatted_headings(self):
        table = self.index.read_text()
        self.index.write_text("`` `x` <!-- ``\n\n## `Swap`\n\n[link](#swap)\n\n" + table)
        self.inventory()

    def test_hidden_headings_are_not_fragment_targets(self):
        for hidden in ("````md\n## Recovery\n````", "<!--\n## Recovery\n-->"):
            self.index.write_text(hidden)
            with self.assertRaises(ValueError):
                check.check_links(self.root, self.index, "[link](#recovery)")

    def test_errors_keep_paths_relative(self):
        for ref in ("docs/missing.md", str(self.root / "private"), "/Users/local/private"):
            with self.assertRaises(ValueError) as caught:
                check.check_links(self.root, self.index, f"[demo]({ref})")
            self.assertNotIn(str(self.root), str(caught.exception))
            self.assertNotIn("/Users/", str(caught.exception))
        with self.assertRaises(ValueError) as caught:
            check.check_links(self.root, self.index, "[bad](AGENTS.md#missing)")
        self.assertIn("AGENTS.md", str(caught.exception))
        self.assertNotIn(str(self.root), str(caught.exception))

    def test_bad_command_arguments_do_not_leak_private_paths(self):
        packages = {"Cargo.toml": {"demo": {"features": {}, "targets": []}}}
        (self.root / "Makefile").write_text("example:\n")
        for prefix in ("cargo test --manifest-path", "cargo test --test", "cargo build -p",
                       "cargo tree --target", "cargo test --features", "make"):
            with self.subTest(prefix=prefix), self.assertRaises(ValueError) as caught:
                check.commands(self.root, f"```sh\n{prefix} /Users/local/private\n```", packages)
            self.assertNotIn("/Users/", str(caught.exception))

    def test_markdown_fence_length_controls_shell_examples(self):
        for body in ("~~~~sh\npython3 missing.py\n~~~~", "````sh\npython3 missing.py\n`````"):
            with self.subTest(body=body), self.assertRaises(ValueError):
                check.commands(self.root, body, {})
        check.commands(self.root, "<!--\n```sh\npython3 missing.py\n```\n-->", {})
        check.commands(self.root, "````md\n```sh\npython3 missing.py\n```\n````", {})

    def test_metadata_failure_never_forwards_cargo_diagnostics(self):
        (self.root / "Cargo.toml").touch()
        def fail(*args, **kwargs):
            self.assertEqual(kwargs.get("stderr"), subprocess.PIPE)
            raise subprocess.CalledProcessError(101, ["cargo"], stderr=b"/Users/local/private")
        with patch("subprocess.run", side_effect=fail), self.assertRaises(ValueError) as caught:
            check.metadata(self.root)
        self.assertIn("Cargo.toml", str(caught.exception))
        self.assertNotIn("/Users/", str(caught.exception))

    def test_cli_does_not_echo_raw_os_errors(self):
        with patch.object(sys, "argv", ["check_skills.py"]), \
                patch.object(check, "candidate", side_effect=OSError("/Users/local/private")), \
                self.assertRaises(SystemExit) as caught:
            check.main()
        self.assertNotIn("/Users/", str(caught.exception))

    def test_finder_metadata_only_ignored_for_regular_files(self):
        entry = self.skill.with_name(".DS_Store")
        entry.write_bytes(b"")
        self.inventory()
        entry.unlink()
        entry.symlink_to(self.index)
        with self.assertRaises(ValueError):
            self.inventory()

    def test_required_and_file_features_follow_local_edges(self):
        target = {"kind": ["test"], "name": "release", "required-features": ["probe"],
                  "src_path": str(self.root / "release.rs")}
        (self.root / "release.rs").write_text('#![cfg(feature = "auth")]\n')
        pkg = {"features": {"probe": [], "auth": [], "all": ["auth", "probe"], "default": ["all"]},
               "targets": [target]}
        def verify(flags):
            check.commands(self.root, f"```sh\ncargo test --test release {flags}\n```", {"Cargo.toml": {"demo": pkg}})
        verify("")
        verify("--no-default-features --features all")
        for flags in ("--features auth", "--features probe", ""):
            with self.subTest(flags=flags), self.assertRaises(ValueError):
                verify("--no-default-features " + flags)

    def test_missing_features_do_not_echo_untrusted_cfg(self):
        source = self.root / "example.rs"
        source.write_text('#![cfg(feature = "/Users/example/private")]\n')
        pkg = {"features": {}, "targets": [{"kind": ["test"], "name": "example", "src_path": str(source)}]}
        with self.assertRaises(ValueError) as caught:
            check.commands(self.root, "```sh\ncargo test --test example\n```", {"Cargo.toml": {"demo": pkg}})
        self.assertNotIn("/Users/", str(caught.exception))

    def test_cargo_and_test_runner_arguments_are_separate(self):
        pkg = {"features": {"release-auth": []},
               "targets": [{"name": "release", "kind": ["test"], "required-features": ["release-auth"]}]}
        def verify(flags):
            command = "cargo test -p demo --test release " + flags
            check.commands(self.root, f"```sh\n{command}\n```", {"Cargo.toml": {"demo": pkg}})
        verify("--features release-auth case -- --exact")
        verify("--features release-auth -- --test ignored --features absent")
        for flags in ("-- --features release-auth", "-- --all-features", "-- -Frelease-auth", "--features --"):
            with self.subTest(flags=flags), self.assertRaises(ValueError):
                verify(flags)

    def test_digest_changes_even_if_frontmatter_stays_equal(self):
        before = self.inventory()
        self.skill.write_text(self.skill.read_text() + "Changed.\n")
        self.assertNotEqual(before, self.inventory())

    def test_metadata_and_index_must_match(self):
        text = self.skill.read_text()
        for invalid in (text.replace("embedded-example", "embedded-other"),
                        text.replace("Compare budgets.", ""), text.replace("name:", "name: duplicate\nname:"),
                        text.replace("Compare budgets.", "[]"), text.split("#")[0]):
            self.skill.write_text(invalid)
            with self.assertRaises(ValueError):
                self.inventory()
        self.skill.write_text(text)
        for bad in ("", self.index.read_text() * 2, "[x](.agents/skills/other/SKILL.md)"):
            self.index.write_text(bad)
            with self.assertRaises(ValueError):
                self.inventory()

    def test_missing_extra_and_linked_inputs_fail(self):
        extra = self.skill.with_name("private.json")
        extra.write_text("{}")
        with self.assertRaises(ValueError):
            self.inventory()
        extra.unlink()
        self.skill.unlink()
        with self.assertRaises(ValueError):
            self.inventory()
        self.skill.symlink_to(self.index)
        with self.assertRaises(ValueError):
            self.inventory()
        self.skill.unlink()
        self.skill.parent.rmdir()
        self.skill.parent.symlink_to(self.root, target_is_directory=True)
        with self.assertRaises(ValueError):
            self.inventory()

    def test_link_targets_and_fragments(self):
        def validate(ref):
            check.check_links(self.root, self.index, f"[example]({ref})")
        target = ".agents/skills/embedded-example/SKILL.md"
        validate(target + "#demo")
        (self.root / "alias").symlink_to(self.skill.parent)
        for folder in ("TARGET", ".GiT", ".WorkTree"):
            (self.root / folder).mkdir()
        for ref in ("TARGET", ".GiT", ".WorkTree", "AGENTS.md/../AGENTS.md", target + "#missing", "missing.md", "../private", "/etc/hosts",
                    "alias/SKILL.md", "file:///private", "target/output.txt"):
            with self.assertRaises(ValueError):
                validate(ref)

    def test_examples_validate_commands_without_running_them(self):
        packages = {"Cargo.toml": {"demo": {"features": {"ok": []},
                    "targets": [{"kind": ["test"], "name": "check"}]}}}
        (self.root / "Makefile").write_text("example:\n")
        def verify(line):
            check.commands(self.root, f"```sh\n{line}\n```", packages)
        with patch("subprocess.run", side_effect=AssertionError("executed example")):
            verify("cargo test -p demo --features ok --test check")
            verify("make example")
            for bad in ("cargo test -p demo --features stale", "cargo test -p bad",
                        "cargo test -p demo --test missing", "python3 -B missing.py",
                        "cargo test --manifest-path gone/Cargo.toml", "make unknown"):
                with self.subTest(bad=bad), self.assertRaises(ValueError):
                    verify(bad)

    def test_manifest_scope_and_repeated_targets(self):
        scope = self.root / "consumer"
        scope.mkdir()
        pkg = {"features": {"one": [], "two": []},
               "targets": [{"kind": ["test"], "name": "example"}]}
        packages = {"consumer/Cargo.toml": {"local": pkg}}
        def verify(line):
            check.commands(self.root, f"```sh\n(\ncd consumer\n{line}\n)\n```", packages)
        verify("cargo test --features=one,two --test example")
        for bad in ("cargo test --test example --test=absent", "cargo build --lib",
                    "cargo test -F one,missing", "cargo test --test", "cargo test -pmissing",
                    "cargo test --features=", "cargo test --target wrong-target"):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                verify(bad)

    def test_duplicate_key_and_version_type_are_checked_even_with_matching_hashes(self):
        expected = {"version": 1, "sha256": self.inventory()}
        lock = self.root / "embedded-skills.lock.json"
        for value in ('true', '1.0', '1, "version": 1'):
            lock.write_text(json.dumps(expected).replace('"version": 1', '"version": ' + value))
            with self.assertRaises(ValueError):
                check.verify_lock(self.root, expected)

    def test_tampered_lock_is_not_refreshed(self):
        expected = {"version": 1, "sha256": self.inventory()}
        lock = self.root / "embedded-skills.lock.json"
        for invalid in ('{"version":1,"version":1,"sha256":{}}', json.dumps(dict(expected, version=2)),
                        json.dumps(dict(expected, sha256={})), "{}", '{"version":true,"sha256":{}}'):
            lock.write_text(invalid)
            with self.assertRaises(ValueError):
                check.verify_lock(self.root, expected)
            self.assertEqual(lock.read_text(), invalid)
        lock.write_text(json.dumps(expected))
        check.verify_lock(self.root, expected)
        lock.rename(self.root / "old")
        lock.symlink_to(self.root / "old")
        with self.assertRaises(ValueError):
            check.verify_lock(self.root, expected)


class RoutingTests(unittest.TestCase):
    """Exercise both real indexes, without invoking cargo or editing project files."""
    def setUp(self):
        self.root = Path(check.__file__).resolve().parents[1]
        self.original = check.read
        self.bench = "embedded-bench-workflow"
        self.logs = "embedded-log-analysis"

    def validate(self, source, edit):
        def changed(root, ref):
            text = self.original(root, ref)
            return edit(text) if str(ref) == source else text
        with patch.object(check, "read", side_effect=changed), \
                patch.object(check, "metadata", return_value={}), patch.object(check, "commands"):
            check.verify_lock(self.root, check.candidate(self.root))

    def test_masked_text_cannot_join_link_parts_or_change_task(self):
        for source in ("AGENTS.md", check.PLAN):
            for mask in ("`wrong`", "<!-- hidden -->"):
                for before in ("](", f"/{self.bench}/SKILL.md"):
                    def edit(text):
                        row = next(line for line in text.splitlines()
                                   if line.startswith("|") and f"/{self.bench}/" in line)
                        split = 1 if before == "](" else len(self.bench) + 2
                        changed = row.replace(before, before[:split] + mask + before[split:])
                        return text.replace(row, changed)
                    with self.subTest(source=source, mask=mask, before=before), self.assertRaises(ValueError):
                        self.validate(source, edit)
        with self.assertRaises(ValueError):
            self.validate("AGENTS.md", lambda text: text.replace("Authorized hardware", "`NOT`Authorized hardware"))

    def test_exchanged_destinations_and_whole_links_are_rejected(self):
        def swap(text):
            return text.replace(self.bench, "TEMP").replace(self.logs, self.bench).replace("TEMP", self.logs)
        for source in ("AGENTS.md", check.PLAN):
            with self.subTest(source=source), self.assertRaises(ValueError):
                self.validate(source, swap)
        with self.assertRaises(ValueError):
            self.validate("AGENTS.md", lambda s: swap(s).replace("[Bench workflow]", "[TEMP]")
                          .replace("[Log analysis]", "[Bench workflow]").replace("[TEMP]", "[Log analysis]"))

    def test_index_order_is_irrelevant_but_incomplete_rows_are_invalid(self):
        def revise(text, truncate):
            lines = text.splitlines()
            first, second = [i for i, line in enumerate(lines) if line.startswith("|") and
                             any(f"/{name}/" in line for name in (self.bench, self.logs))]
            if truncate:
                lines[first] = lines[first].rsplit("|", 2)[0] + "|"
            else:
                lines[first], lines[second] = lines[second], lines[first]
            return "\n".join(lines) + "\n"
        for source in ("AGENTS.md", check.PLAN):
            self.validate(source, lambda text: revise(text, False))
            with self.subTest(source=source), self.assertRaises(ValueError):
                self.validate(source, lambda text: revise(text, True))
