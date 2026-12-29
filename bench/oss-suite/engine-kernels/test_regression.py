"""Exercise the CLI on real launch data with controlled mutations."""
import csv
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent
RUNS = [ROOT / "metal-results" / f"{seed}.csv" for seed in (921, 922, 923)]


class RegressionTest(unittest.TestCase):
    def check_exit(self, files, expected):
        result = subprocess.run(
            [sys.executable, "-B", ROOT / "regression.py", "--limit-percent", "10", *files],
            capture_output=True, text=True,
        )
        self.assertEqual(result.returncode, expected, result.stdout + result.stderr)
        return result.stdout

    def test_seeded_regression(self):
        self.check_exit(RUNS, 0)
        self.check_exit([RUNS[0]] * 3, 2)
        with tempfile.TemporaryDirectory() as folder:
            paths = RUNS.copy()
            for i in range(2):
                with RUNS[i].open(newline="") as stream:
                    rows = list(csv.DictReader(stream))
                for row in rows:
                    if row["batch"] == "Zstandard" and row["language"] == "Arvel":
                        row["elapsed_ns"] = str(2 * int(row["elapsed_ns"]))
                paths[i] = Path(folder) / RUNS[i].name
                with paths[i].open("w", newline="") as stream:
                    writer = csv.DictWriter(stream, fieldnames=list(rows[0]))
                    writer.writeheader()
                    writer.writerows(rows)
                output = self.check_exit(paths, i)
            self.assertRegex(output, r"Zstandard\t[^\t]+\t2\t3")
            paths[0].write_text("batch,language\n")
            self.check_exit(paths, 2)


if __name__ == "__main__":
    unittest.main()
