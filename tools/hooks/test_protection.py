# SPDX-License-Identifier: GPL-3.0-or-later
from test_install import Clone


class Protection(Clone):
    def test_advice(self):
        (self.root / "link").symlink_to(self.root.parent)

        def check(command, tool="Bash"):
            return self.fire("PreToolUse", tool_name=tool, tool_input={"command": command})

        for command in ("git -C .. reset --hard", "git worktree remove -f other",
                        "git clean -fdx", "git add 'personal save.EEP'", "rm link/file",
                        "cd .. && git reset --hard", "echo abc > private.z64"):
            result = check(command)
            self.assertEqual(list(result), ["systemMessage"])
            self.assertNotIn("unavailable", str(result))
            self.assertNotIn(command, str(result))
        self.assertIn("systemMessage", check("*** Move to: ../other", "apply_patch"))
        for command in ("git status", "cargo build", "touch local", "git add src/lib.rs"):
            self.assertFalse(check(command))

    def setUp(self):
        super().setUp()
        self.manage("install", "--codex")
        (self.root / ".codex/.gitignore").write_text("/hooks.json\n")

    def advice(self, command):
        result = self.fire("PreToolUse", tool_name="Bash", tool_input={"command": command})
        self.assertLessEqual(result.keys(), {"systemMessage"})
        message = result.get("systemMessage", "")
        self.assertNotIn("unavailable", message)
        return message

    def test_staging_scope(self):
        sub = self.root / "sub"
        sub.mkdir()
        (self.root / ".gitignore").write_text("*.eep\n")
        (sub / "private.eep").touch()
        self.assertFalse(self.advice("git add -A"))
        self.assertIn("private inputs", self.advice("git add -f sub"))
        save = self.root / "user file.sav"
        save.touch()
        for command in ("git add .", "git add -A", "git add --all", "git -C sub add -A",
                        "git status && git add .", "git add -- '*.sav'"):
            self.assertIn("private inputs", self.advice(command), command)
        for command in ("git add -u", "git add sub", "git -C sub add .",
                        "git status && git add README.md", "git add . ':!*.sav'"):
            self.assertFalse(self.advice(command), command)
        self.git("add", "user file.sav")
        save.write_bytes(b"synthetic")
        self.assertIn("private inputs", self.advice("git add -u"))
        save.unlink()
        self.assertFalse(self.advice("git add -A"))

    def test_sources_and_redirection(self):
        for command in ("cp 'file name.SAV' ordinary.dat", "mv -- -input.eep safe.txt",
                        "git mv private.mpk renamed", "git status && cp x.sav out",
                        "cat safe > 'private file.z64'", "git status; git reset --hard"):
            self.assertTrue(self.advice(command), command)
        for command in ("cp ../public.txt local", "git diff && git add README.md",
                        "rg 'add' README.md", "git status --short", "git add 'a;b.md'"):
            self.assertFalse(self.advice(command), command)

    def test_fixture_provenance(self):
        from test_install import SOURCE
        root = SOURCE.parents[1]
        for original in root.glob("crates/*/tests/fixtures/**/*.z64"):
            relative = original.relative_to(root)
            path = self.root / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(original.read_bytes())
            command = f"git add -- {relative}"
            self.assertFalse(self.advice(command))
            self.assertFalse(self.advice("git add -A"))
            path.chmod(0o755)
            self.assertIn("private inputs", self.advice(command))
            path.chmod(0o644)
            path.write_bytes(b"modified")
            self.assertIn("private inputs", self.advice(command))
            self.assertIn("private inputs", self.advice("git add ."))
            path.unlink()
            path.symlink_to(original)
            self.assertIn("private inputs", self.advice(command))
            path.unlink()

    def test_bulk_staging_with_redirection(self):
        commands = ["git add -A >|log", "git add -A 2>&1", "git status && git add -A 2>&1 | head",
                    "git add --all >log", "git add -A >/dev/null 2>&1",
                    "git add --all # stage changes", "git add -A #comment",
                    "echo '#' && git add -A"]
        for command in commands:
            self.assertFalse(self.advice(command), command)
        self.assertIn("private inputs", self.advice("git add -A 2> file.sav"))
        self.assertIn("hard reset", self.advice("git status && git -c color.ui=never reset --hard"))
        (self.root / "untracked.sav").touch()
        for command in commands:
            self.assertIn("private inputs", self.advice(command), command)

    def test_numeric_directory_is_not_a_descriptor(self):
        directory = self.root / "2026"
        directory.mkdir()
        (directory / "synthetic.sav").touch()
        self.assertIn("private inputs", self.advice("git add -- 2026 >log"))
        self.assertFalse(self.advice("git add README.md 2>log"))

    def test_quoted_operators_and_dry_runs(self):
        (self.root / "x.sav").touch()
        for command in ("echo '>' x.sav", "printf '%s' ';' cp x.sav out",
                        r"echo \> x.sav", "git add --dry-run -A", "git add -An x.sav"):
            with self.subTest(command=command):
                self.assertFalse(self.advice(command))
        for command in ("echo '>' >|x.sav", "git add --dry-run -A >x.sav",
                        "git add -- --dry-run x.sav", "echo ';' && cp 'x.sav' out"):
            self.assertIn("private inputs", self.advice(command), command)

    def test_dry_run_override_and_pathspec_argument(self):
        (self.root / "x.sav").touch()
        (self.root / "-n").write_text("x.sav\n")
        for args in (["-n", "--no-dry-run", "-A"], ["--dry-run", "--no-dry-run", "x.sav"],
                     ["--pathspec-from-file", "-n"]):
            self.assertIn("private inputs", self.advice("git add " + " ".join(args)))
            self.git("add", *args)
            self.assertIn("x.sav", self.git("diff", "--cached", "--name-only"))
            self.git("reset", "-q")
        self.assertFalse(self.advice("git add --no-dry-run -nA"))

    def test_unsupported_operations_are_uncertain(self):
        for command in ("git --literal-pathspecs add x.sav", "git add --al",
                        "git add --dr -A", "git add --renormalize .",
                        "git add $FILES", "cp \"$SAVE\" ordinary", "env git add x.sav"):
            self.assertIn("Uncertain", self.advice(command), command)

    def test_config_override_changes_ignores(self):
        excludes = self.root.parent / "excludes"
        excludes.write_text("*.sav\n")
        self.git("config", "core.excludesFile", str(excludes))
        (self.root / "synthetic.sav").touch()
        self.assertFalse(self.advice("git add -A"))
        args = ["-c", "core.excludesFile=/dev/null", "add", "-A"]
        self.assertIn("Uncertain", self.advice("git " + " ".join(args)))
        self.git(*args)
        self.assertIn("synthetic.sav", self.git("diff", "--cached", "--name-only"))
