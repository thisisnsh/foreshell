"""Exercise both update paths without touching the network or the user's install."""
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile
import unittest

EXE = Path(__file__).resolve().parents[1] / "target/release/foreshell"


def script(path, body):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("#!/bin/sh\nset -eu\n" + body)
    path.chmod(0o755)


class Update(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.entry = self.root / ".foreshell/bin/foreshell"
        self.entry.parent.mkdir(parents=True)
        self.env = dict(os.environ, HOME=tmp.name, FORESHELL_HOME=str(self.entry.parent.parent),
                        PATH=f"{tmp.name}/bin:" + os.environ["PATH"])
        self.log = self.root / "log"
        self.config = self.entry.parent.parent / "config.json"
        self.config.write_text('{"llm":{"enabled":false}}')
        self.new = self.root / "release/bin/foreshell"
        script(self.new, 'echo "$*" >> "$HOME/log"\n[ "$1" != --version ] || echo "foreshell 0.2.0"\n')

    def update(self, *args, success=True):
        result = subprocess.run([self.entry, "update", *args], env=self.env, cwd=self.root,
                                timeout=10, capture_output=True, text=True)
        self.assertEqual(result.returncode == 0, success, result.stderr + result.stdout)
        self.assertEqual(self.config.read_text(), '{"llm":{"enabled":false}}')

    def test_installer(self):
        shutil.copy2(EXE, self.entry)
        script(self.root / "bin/curl", """
echo "$2" >> "$HOME/log"
case "$2" in
    *.sha256) cp "$HOME/sum" "$4" ;;
    *) cp "$HOME/archive" "$4" ;;
esac
""")
        archive = self.root / "archive"
        with tarfile.open(archive, "w:gz") as tar:
            tar.add(self.new, arcname="release/foreshell")
        self.env.update(FORESHELL_URL="https://invalid.example", FORESHELL_VERSION="3.2.1")
        self.update("../version", success=False)
        self.assertFalse(self.log.exists())
        checksum = self.root / "sum"
        checksum.write_text("broken")
        self.update(success=False)
        self.assertIn("/latest/download/", self.log.read_text())
        checksum.write_text(hashlib.sha256(archive.read_bytes()).hexdigest())
        self.update("0.3.0", success=False)  # valid checksum, wrong version
        self.assertEqual(self.entry.read_bytes(), EXE.read_bytes())
        self.update("0.2.0")
        self.assertIn("/download/v0.2.0/", self.log.read_text())
        self.assertIn("start --quiet", self.log.read_text())
        self.assertEqual(self.entry.read_bytes(), self.new.read_bytes())

    def test_homebrew(self):
        old = self.root / "Cellar/foreshell/0.4.0/bin/foreshell"
        old.parent.mkdir(parents=True)
        shutil.copy2(EXE, old)
        self.entry.symlink_to(old)
        script(self.root / "bin/brew", """
echo "$*" >> "$HOME/log"
[ "$1" != "${FAIL:-}" ] || exit 1
if [ "$1" = --prefix ]; then echo "$HOME/release"; fi
""")
        self.env["FAIL"] = "install"
        self.update("0.2.0", success=False)
        self.assertTrue(self.log.read_text().endswith("\nlink foreshell\n"))
        self.assertEqual(self.entry.resolve(), old.resolve())
        del self.env["FAIL"]
        self.update("v0.2.0")
        self.assertIn("link thisisnsh/foreshell/foreshell@0.2.0", self.log.read_text())
        self.assertEqual(self.entry.resolve(), self.new.resolve())
        self.entry.unlink()
        self.entry.symlink_to(old)
        self.update()
        self.assertIn("upgrade thisisnsh/foreshell/foreshell", self.log.read_text())
        (old.parents[1] / "INSTALL_RECEIPT.json").write_text('{"source":{"tap":"thisisnsh/tap"}}')
        self.entry.unlink()
        self.entry.symlink_to(old)
        self.update()
        self.assertIn("upgrade thisisnsh/tap/foreshell", self.log.read_text())


if __name__ == "__main__":
    unittest.main()
