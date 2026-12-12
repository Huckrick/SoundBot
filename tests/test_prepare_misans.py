"""Keep official font downloads retryable while preserving fail-closed validation."""

import io
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch
from urllib.error import HTTPError

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import prepare_misans


class FontDownloadTests(unittest.TestCase):
    def test_gateway_timeout_retries_then_replaces_partial_archive(self):
        with tempfile.TemporaryDirectory() as directory:
            target = Path(directory) / "font.zip"
            target.write_bytes(b"incomplete")
            error = HTTPError("https://example.invalid/font.zip", 504, "Timeout", {}, None)
            with patch.object(prepare_misans, "urlopen", side_effect=[error, io.BytesIO(b"complete")]) as request, \
                    patch.object(prepare_misans.time, "sleep") as sleep:
                prepare_misans.download_archive("https://example.invalid/font.zip", target)
            self.assertEqual(target.read_bytes(), b"complete")
            self.assertEqual(request.call_count, 2)
            sleep.assert_called_once_with(2)

    def test_permanent_failure_does_not_retry(self):
        with tempfile.TemporaryDirectory() as directory:
            target = Path(directory) / "font.zip"
            error = HTTPError("https://example.invalid/font.zip", 404, "Not found", {}, None)
            with patch.object(prepare_misans, "urlopen", side_effect=error) as request, \
                    patch.object(prepare_misans.time, "sleep") as sleep:
                with self.assertRaises(HTTPError):
                    prepare_misans.download_archive("https://example.invalid/font.zip", target)
            self.assertFalse(target.exists())
            self.assertEqual(request.call_count, 1)
            sleep.assert_not_called()

    def test_transient_failures_have_a_bounded_retry_count(self):
        with tempfile.TemporaryDirectory() as directory:
            target = Path(directory) / "font.zip"
            with patch.object(prepare_misans, "urlopen", side_effect=TimeoutError) as request, \
                    patch.object(prepare_misans.time, "sleep") as sleep:
                with self.assertRaises(TimeoutError):
                    prepare_misans.download_archive("https://example.invalid/font.zip", target)
            self.assertFalse(target.exists())
            self.assertEqual(request.call_count, 4)
            self.assertEqual(sleep.call_count, 3)


if __name__ == "__main__":
    unittest.main()
