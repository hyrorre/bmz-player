"""Make the three CSV files of the Air -GOD- judgement test from an OpenLR2 replay.

`legacy_matches_openlr2_recorded_judgement_of_air_god` (bmz-gameplay) reads them from
the folder in `BMZ_LEGACY_AIR_GOD_DIR`. The chart is a third party's and the replay is a
personal play, so the CSV files are not in the repository.

- air_god_notes.csv: `lane,time_ms`. The notes of the chart as OpenLR2 loads it without
  RANDOM (the oracle's `N` lines, mines left out), `(int)realTiming`, lanes 0..7 in order.
- air_god_presses.csv: `op,time_ms`. The key-down edges (op 0..7, value 1) of the replay.
- air_god_judgements.csv: `time_ms,judge`. The recorded judgements (op 210).
  5=PGREAT 4=GREAT 3=GOOD 2=BAD 1=POOR 0=EMPTY POOR.

The oracle is the executable `build_openlr2_oracle.ps1` makes.
"""

import argparse
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from replay_to_oracle import oracle_input, records  # noqa: E402


def notes_csv(oracle: Path, chart: str, replay: bytes) -> list[str]:
    """The oracle's loaded notes, with the replay's arrangement turned off."""
    oracle = oracle.resolve()
    lines = []
    for line in oracle_input(chart, replay, 7).splitlines():
        key = line.split(" ", 1)[0]
        if key == "random":
            line = "random 0 0"
        elif key == "randfix":
            line = "randfix 0 0"
        elif key == "randsc":
            line = "randsc 0 0"
        elif key == "e":
            continue
        lines.append(line)
    proc = subprocess.run([str(oracle)], input=("\n".join(lines) + "\n").encode("utf-8"),
                          capture_output=True, cwd=oracle.parent, timeout=600, check=True)
    rows = ["# lane,time_ms (truncated #RANK 3 / BPM 180 chart positions)"]
    for line in proc.stdout.decode("utf-8", "replace").splitlines():
        parts = line.split(",")
        if parts[0] != "N":
            continue
        lane, real_timing, mine = int(parts[1]), float(parts[3]), int(parts[5])
        if lane < 8 and mine < 0:
            rows.append(f"{lane},{int(real_timing)}")
    return rows


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawTextHelpFormatter)
    parser.add_argument("--oracle", type=Path, required=True, help="openlr2_oracle.exe")
    parser.add_argument("--chart", required=True, help="the chart (air7god.bme)")
    parser.add_argument("--replay", type=Path, required=True, help="the .lr2rep of the play")
    parser.add_argument("--output", type=Path, required=True, help="folder for the three CSV files")
    args = parser.parse_args()
    replay = args.replay.read_bytes()
    args.output.mkdir(parents=True, exist_ok=True)
    rows = records(replay)
    presses = ["# op,time_ms (op 0-7 = P1 input lanes in the .lr2rep)"]
    presses += [f"{op},{ms}" for ms, op, value in rows if op <= 7 and value == 1]
    judgements = ["# time_ms,judge (op 210 of the .lr2rep; 5=PGREAT 4=GREAT 3=GOOD 2=BAD 1=POOR 0=EMPTY POOR)"]
    judgements += [f"{ms},{value}" for ms, op, value in rows if op == 210]
    files = {
        "air_god_notes.csv": notes_csv(args.oracle, args.chart, replay),
        "air_god_presses.csv": presses,
        "air_god_judgements.csv": judgements,
    }
    for name, lines in files.items():
        (args.output / name).write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")
        print(f"{name}: {len(lines) - 1} rows")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
