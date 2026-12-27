"""The shared cases of `cases/` through the headless OpenLR2 oracle.

Each case is a chart (`chart.bms`), its input (`case.json`: key mode, the placement option
that a replay stores as op 103 (and optionally `seed`, `arrange_2p`, `randsc`, `randsc_2p`, `dpflip`), and key edges as `[ms, lane, 1|0]`) and the judgements (`J`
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
from fuzz import dp_matrix  # noqa: E402
from loader_vs_oracle import run_oracle  # noqa: E402
from replay_to_oracle import oracle_input  # noqa: E402

CASES = Path(__file__).with_name("cases")
ORACLE = os.environ.get("OPENLR2_ORACLE")

HEADER = [(105, 0), (107, 0), (201, 0), (202, 0), (204, 0), (205, 0), (90, 0)]


def replay(case: dict) -> bytes:
    """The replay of a case. Edges use replay opcodes (20..27 on the second side)."""
    rows = [(0, op, value) for op, value in HEADER]
    rows += [(0, 103, case["arrange"]), (0, 200, case.get("seed", 1)), (0, 153, case.get("arrange_2p", 0)),
             (0, 106, case.get("randsc", 0)), (0, 156, case.get("randsc_2p", 0)),
             (0, 155, 0), (0, 157, 0), (0, 206, case.get("dpflip", 0)), (0, 101, 0)]
    rows += [tuple(edge) for edge in case["edges"]]
    return b"".join(struct.pack("<iB3xi", *row) for row in rows)


def judged(text: str) -> list[str]:
    return [line.strip() for line in text.splitlines() if line.startswith(("J,", "M,"))]


def dp_placements(oracle: Path, mode: int) -> list[str]:
    """Lane at each distinct head/mine time on the shared DP chart, in LR2 numbering."""
    path = CASES / f"dp_flip_{mode}k" / "chart.bms"
    columns = ("arrange", "arrange_2p", "randsc", "randsc_2p", "dpflip")
    rows = []
    # These seeds distinguish all 50 layouts in each mode (391 alone
    # shuffles the five-key RANDOM table to the identity).
    seed = {10: 1, 14: 391}[mode]
    for case in dp_matrix([seed]):
        if case["keymode"] != mode:
            continue
        config = tuple(case[key] for key in columns)
        lines = run_oracle(oracle, {"path": path.resolve(), "keymode": mode}, case["lr2_seed"], config, 10)
        notes = sorted((int(f[3]), int(f[1])) for f in (line.split(",") for line in lines) if f[0] == "N")
        times = [time for time, _ in notes]
        header = ",".join(("seed", *columns, *map(str, times)))
        if not rows:
            rows.append(header)
        if header != rows[0] or not times or len(times) != len(set(times)):
            raise ValueError(f"{mode}K {config}: expected a single object at each head time")
        rows.append(",".join(map(str, (seed, *config, *(lane for _, lane in notes)))))
    return rows


@unittest.skipUnless(ORACLE and Path(ORACLE).is_file(), "OPENLR2_ORACLE is not set")
class OracleCaseTests(unittest.TestCase):
    def test_player_dp_placement_tables(self):
        for mode in (10, 14):
            with self.subTest(mode=mode):
                path = CASES / f"dp_flip_{mode}k" / "placements.csv"
                self.assertEqual(dp_placements(Path(ORACLE).resolve(), mode),
                                 path.read_text(encoding="utf-8").splitlines())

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
