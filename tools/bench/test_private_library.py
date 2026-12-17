# SPDX-License-Identifier: GPL-3.0-or-later
"""Offline tests with original in-memory data and no provider credentials."""

import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch
import zipfile

spec = importlib.util.spec_from_file_location("library", Path(__file__).with_name("private_library.py"))
library = importlib.util.module_from_spec(spec)
spec.loader.exec_module(library)


class LibraryTests(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.cache = Path(work.name)
        self.name = "roms/gb/Test #1 + 2.gb"

    def test_auth_and_escaped_url(self):
        with patch.dict(os.environ, {"PINCH64_LIBRARY_HOST": "example.invalid"}, clear=True), \
                patch.object(library.urllib.request, "build_opener") as build:
            response = build.return_value.open.return_value
            response.status = 200
            response.read.return_value = b"hello"
            self.assertEqual(library.download(self.name), b"hello")
            request = build.return_value.open.call_args.args[0]
            self.assertEqual(request.full_url, "https://example.invalid/roms/gb/Test%20%231%20%2B%202.gb")
            self.assertEqual(dict(request.header_items()), {"User-agent": "pinch64-private-library/1"})
            os.environ.update(PINCH64_CF_CLIENT_ID="id", PINCH64_CF_CLIENT_SECRET="example")
            library.download(library.INDEX)
            headers = dict(build.return_value.open.call_args.args[0].header_items())
            self.assertEqual(headers["User-agent"], "pinch64-private-library/1")
            self.assertEqual(headers["Cf-access-client-id"], "id")
            self.assertEqual(headers["Cf-access-client-secret"], "example")
            with self.assertRaises(ValueError):
                build.call_args.args[0].redirect_request()

    def test_private_cache_rejects_checkout_and_redirected_home_cache(self):
        checkout = Path(library.__file__).resolve().parents[2]
        with patch.object(Path, "home", return_value=checkout):
            with self.assertRaisesRegex(ValueError, "outside"):
                library.private_cache()
        (self.cache / ".cache").symlink_to(checkout, target_is_directory=True)
        with patch.object(Path, "home", return_value=self.cache):
            with self.assertRaisesRegex(ValueError, "outside"):
                library.private_cache()

    def test_malformed_secret_is_never_echoed(self):
        result = subprocess.run(
            [os.sys.executable, "-I", library.__file__, "list", "sample"],
            env={"HOME": str(self.cache), "PINCH64_LIBRARY_HOST": "example.invalid",
                 "PINCH64_CF_CLIENT_ID": "id", "PINCH64_CF_CLIENT_SECRET": "sentinel\n"},
            capture_output=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b"credential format", result.stderr)
        self.assertNotIn(b"sentinel", result.stderr + result.stdout)

    def test_reuse_and_corruption(self):
        data = b"fixture"
        digest = hashlib.sha256(data).hexdigest()
        index = json.dumps({self.name: digest}).encode()
        with patch.object(library, "download", side_effect=[index, data]) as fetch:
            items = library.catalog(self.cache, False)
            path = library.prepare(self.cache, self.name, items[self.name], False)
            path.write_bytes(b"modified working copy")
            self.assertEqual(library.catalog(self.cache, True), items)
            self.assertEqual(library.prepare(self.cache, self.name, digest, True).read_bytes(), data)
            self.assertEqual(fetch.call_count, 2)
            (self.cache / (digest + ".source")).write_bytes(b"bad")
            with self.assertRaisesRegex(ValueError, "corrupt"):
                library.prepare(self.cache, self.name, digest, True)

    def test_bad_download_and_bad_index_never_published(self):
        with patch.object(library, "download", return_value=b"wrong"):
            with self.assertRaisesRegex(ValueError, "mismatch"):
                library.prepare(self.cache, self.name, "0" * 64, False)
        with patch.object(library, "download", return_value=json.dumps({"roms/../x": "0"*64})):
            with self.assertRaises(ValueError):
                library.catalog(self.cache, False)
        self.assertFalse(list(self.cache.iterdir()))

    def unpack(self, ext, data):
        with patch.object(library, "download", return_value=data):
            return library.prepare(self.cache, self.name + ext, hashlib.sha256(data).hexdigest(), False)

    def test_zip_member_names_never_become_output_paths(self):
        buf = io.BytesIO()
        with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as archive:
            archive.writestr("../../outside.gb", b"fixture")
        output = self.unpack(".zip", buf.getvalue())
        self.assertEqual(output.parent, self.cache)
        self.assertEqual(output.read_bytes(), b"fixture")
        with zipfile.ZipFile(buf, "a") as archive:
            archive.writestr("second.gb", b"extra")
        with self.assertRaises(ValueError):
            self.unpack(".zip", buf.getvalue())

    def test_limits(self):
        for data in (b"", b"over"):
            with self.assertRaises(ValueError):
                library.read_limited(io.BytesIO(data), 3)

    def test_7z(self):
        tool = shutil.which("7zz") or shutil.which("7z")
        if not tool:
            self.skipTest("optional 7-Zip unavailable")
        folder = self.cache / "folder"
        folder.mkdir()
        (folder / "sample.z64").write_bytes(b"fixture")
        subprocess.run([tool, "a", "test.7z", "folder"], cwd=self.cache,
                       stdout=subprocess.DEVNULL, check=True)
        output = self.unpack(".7z", (self.cache / "test.7z").read_bytes())
        self.assertEqual(output.suffix, ".z64")
        self.assertEqual(output.read_bytes(), b"fixture")
        (folder / "second.z64").write_bytes(b"other")
        subprocess.run([tool, "a", "multi.7z", "folder"], cwd=self.cache,
                       stdout=subprocess.DEVNULL, check=True)
        with self.assertRaisesRegex(ValueError, "one 7z file"):
            self.unpack(".7z", (self.cache / "multi.7z").read_bytes())
