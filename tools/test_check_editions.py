import contextlib
import io
import os
import subprocess
import unittest
from unittest.mock import patch

import check_editions


class EditionChecks(unittest.TestCase):
    @patch.dict(os.environ, VINT_OWNED_ADDONS="0", VINT_DATA_DIR="private")
    def test_each_renderer_checks_isolated_choices(self):
        for host, package in (("regular", "vint-hle"), ("native", "enginehook-hle")):
            with patch("subprocess.run") as run, contextlib.redirect_stdout(io.StringIO()):
                run.return_value = subprocess.CompletedProcess([], 0, "test result: ok. 1 passed;")
                check_editions.check(host)
                calls = run.call_args_list
                self.assertEqual([c.kwargs["env"].get("VINT_OWNED_ADDONS") for c in calls],
                                 [None, "ultimate", "vintage", "0", "1"])
                for call in calls:
                    self.assertIn(package, call.args[0])
                    self.assertIn("--exact", call.args[0])
                    self.assertNotIn("VINT_DATA_DIR", call.kwargs["env"])
                self.assertEqual(os.environ["VINT_OWNED_ADDONS"], "0")

    def test_missing_skipped_or_failed_test_stops_the_job(self):
        for code, message, error in [
            (0, "test result: ok. 0 passed; 0 failed; 0 ignored", SystemExit),
            (0, "test result: ok. 0 passed; 0 failed; 1 ignored", SystemExit),
            (1, "test result: FAILED.", subprocess.CalledProcessError),
        ]:
            with patch("subprocess.run") as run, contextlib.redirect_stdout(io.StringIO()):
                run.return_value = subprocess.CompletedProcess([], code, message)
                with self.assertRaises(error):
                    check_editions.check("native")
                run.assert_called_once()
