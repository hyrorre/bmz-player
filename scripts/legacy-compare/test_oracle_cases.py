"""The shared cases of `cases/` through the headless OpenLR2 oracle.

Each case is a chart (`chart.bms`), its input (`case.json`: key mode, the placement option
that a replay stores as op 103 (and optionally `seed`, `arrange_2p`, `randsc`, `randsc_2p`), and key edges as `[ms, lane, 1|0]`) and the judgements (`J`
lines) and mine hits (`M` lines) expected of it (`expected.csv`). The BMZ runner gives the same
lines for the same cases: `cargo test --package bmz-gameplay --example legacy_compare`.

The test needs the oracle (`build_openlr2_oracle.ps1`). Set `OPENLR2_ORACLE` to its
`openlr2_oracle.exe`; without it the test is skipped.
"""

import os
import struct
import subprocess
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from replay_to_oracle import oracle_input  # noqa: E402

CASES = Path(__file__).with_name("cases")
ORACLE = os.environ.get("OPENLR2_ORACLE")

HEADER = [(105, 0), (107, 0), (201, 0), (202, 0), (204, 0), (205, 0), (206, 0), (90, 0)]


def replay(case: dict) -> bytes:
    """The replay of a case. `seed`, `arrange_2p`, `randsc` and `randsc_2p` are optional."""
    rows = [(0, op, value) for op, value in HEADER]
    rows += [(0, 103, case["arrange"]), (0, 200, case.get("seed", 1)), (0, 153, case.get("arrange_2p", 0)),
             (0, 106, case.get("randsc", 0)), (0, 156, case.get("randsc_2p", 0)),
             (0, 155, 0), (0, 157, 0), (0, 101, 0)]
    rows += [tuple(edge) for edge in case["edges"]]
    return b"".join(struct.pack("<iB3xi", *row) for row in rows)


def judged(text: str) -> list[str]:
    return [line.strip() for line in text.splitlines() if line.startswith(("J,", "M,"))]


@unittest.skipUnless(ORACLE and Path(ORACLE).is_file(), "OPENLR2_ORACLE is not set")
class OracleCaseTests(unittest.TestCase):
    def test_every_case_gives_its_expected_judgements(self):
        import json

        names = sorted(path.name for path in CASES.iterdir() if path.is_dir())
        self.assertTrue(names)
        oracle = Path(ORACLE).resolve()
        for name in names:
            with self.subTest(case=name):
                case = json.loads((CASES / name / "case.json").read_text(encoding="utf-8"))
                chart = str((CASES / name / case.get("chart", "chart.bms")).resolve())
                text = oracle_input(chart, replay(case), case["keymode"])
                run = subprocess.run([str(oracle)], input=text.encode("utf-8"), capture_output=True,
                                     cwd=oracle.parent, timeout=600)
                self.assertEqual(run.returncode, 0, run.stderr.decode("utf-8", "replace"))
                expected = (CASES / name / "expected.csv").read_text(encoding="utf-8")
                self.assertEqual(judged(run.stdout.decode("utf-8", "replace")), judged(expected))


if __name__ == "__main__":
    unittest.main()
