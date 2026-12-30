"""Differential check: OpenLR2 code (oracle) vs BMZ LR2 on identical inputs.

For every play compared by compare.py, the recorded key edges are passed to
both the headless OpenLR2 oracle and the BMZ runner (legacy_compare with
`oracle_output_path`). Both see the same poll times, so any difference is a
behaviour difference of the two programs, not of the recording clock.

Compared per play:
- judgements: (poll ms, OpenLR2 lane, judge) in order
- mine hits: (poll ms, lane, damage) in order
- state after each poll with an event: GROOVE/HARD/DEATH/EASY gauge values,
  EX, combo, max combo, judge counts and processed notes
- closing: whether and at which poll the selected gauge stops play
The recorded OpenLR2 judgements are reported alongside.
"""

import argparse
from contextlib import closing
import json
import os
import sqlite3
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from replay_to_oracle import oracle_input, records  # noqa: E402

GAUGES = ("groove", "hard", "death", "easy")


def keymodes(root: Path) -> dict[tuple[str, Path], int]:
    # Use the same root as compare.py, including when it is a junction.
    root = root.resolve()
    uri = (root / "LR2files/Database/song.db").as_uri() + "?mode=ro"
    with closing(sqlite3.connect(uri, uri=True)) as db:
        return {(h.lower(), Path(os.path.abspath(root / path))): int(m)
                for h, path, m in db.execute("SELECT hash, path, mode FROM song")}


def parse(lines: list[str]) -> dict:
    out = {"J": [], "M": [], "S": [], "E": None, "R": {}}
    for line in lines:
        f = line.strip().split(",")
        if f[0] == "J":
            out["J"].append((int(f[1]), int(f[2]), int(f[3])))
        elif f[0] == "M":
            out["M"].append((int(f[1]), int(f[2]), round(float(f[3]))))
        elif f[0] == "S":
            out["S"].append((int(f[1]), [float(x) for x in f[2:6]], [int(x) for x in f[8:]]))
        elif f[0] == "E":
            out["E"] = (int(f[1]), f[2])
        elif f[0] == "R" and f[1] == "ghost":
            out["R"]["ghost"] = line.strip()[len("R,ghost,"):]
        elif f[0] in ("R", "G"):
            # The CustomIR submission fields. Doubles compare by value
            # (C prints %.17g, Rust the shortest round trip).
            out["R"][f"{f[0]}.{f[1]}"] = [float(x) for x in f[2:]]
    return out


def compare_submission(oracle: dict, bmz: dict):
    """First differing CustomIR field, or None. Missing on both sides is equal."""
    for key in sorted(set(oracle["R"]) | set(bmz["R"])):
        o, b = oracle["R"].get(key), bmz["R"].get(key)
        if o != b:
            if isinstance(o, list) and isinstance(b, list) and len(o) == len(b):
                i = next(i for i, (x, y) in enumerate(zip(o, b)) if x != y)
                return {"field": key, "index": i, "oracle": o[i], "bmz": b[i]}
            return {"field": key, "oracle": o, "bmz": b}
    return None


def first_diff(a: list, b: list):
    for i, (x, y) in enumerate(zip(a, b)):
        if x != y:
            return {"index": i, "oracle": x, "bmz": y}
    if len(a) != len(b):
        i = min(len(a), len(b))
        return {"index": i, "oracle": a[i] if i < len(a) else None, "bmz": b[i] if i < len(b) else None}
    return None


def compare(oracle: dict, bmz: dict, tolerance: float, gauges: tuple = (0, 1, 2, 3)) -> dict:
    """`gauges` are the indices of GAUGES that BMZ has; a grade course has no EASY."""
    course = "R.clear" in bmz["R"]
    result = {
        "judgements": first_diff(oracle["J"], bmz["J"]),
        "mines": first_diff(oracle["M"], bmz["M"]),
        "closing": None,
        "state": None,
        "gauge_max_abs_diff": [0.0] * 4,
        "submission": None if course else compare_submission(oracle, bmz),
    }
    if course:
        # A course stage has no submission; only its lamp (clearType) is compared.
        lamp = oracle["R"]["R.score"][5]
        if lamp != bmz["R"]["R.clear"][0]:
            result["submission"] = {"field": "clear", "oracle": lamp, "bmz": bmz["R"]["R.clear"][0]}
    if oracle["E"] and bmz["E"] and (oracle["E"][1] == "closed" or bmz["E"][1] == "closed") and oracle["E"] != bmz["E"]:
        result["closing"] = {"oracle": oracle["E"], "bmz": bmz["E"]}
    o_states = {ms: (hp, rest) for ms, hp, rest in oracle["S"]}
    b_states = {ms: (hp, rest) for ms, hp, rest in bmz["S"]}
    if set(o_states) != set(b_states):
        only = sorted(set(o_states) ^ set(b_states))
        result["state"] = {"poll_set_differs_at": only[:5]}
    for ms in sorted(set(o_states) & set(b_states)):
        (ohp, orest), (bhp, brest) = o_states[ms], b_states[ms]
        for i in gauges:
            result["gauge_max_abs_diff"][i] = max(result["gauge_max_abs_diff"][i], abs(ohp[i] - bhp[i]))
        # `not <=` so that a gauge BMZ lacks (nan) counts as a difference.
        if result["state"] is None and (orest != brest or any(not abs(ohp[i] - bhp[i]) <= tolerance for i in gauges)):
            result["state"] = {"ms": ms, "oracle": [ohp, orest], "bmz": [bhp, brest]}
    result["equal"] = all(result[k] is None for k in ("judgements", "mines", "closing", "state", "submission"))
    return result


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--results", required=True, help="compare.py output directory")
    parser.add_argument("--oracle", required=True)
    parser.add_argument("--runner", required=True, help="legacy_compare example executable")
    parser.add_argument("--openlr2", default=os.environ.get("OPENLR2_DIR"), required="OPENLR2_DIR" not in os.environ)
    parser.add_argument("--output", required=True)
    parser.add_argument("--hang-timeout", type=float, default=120.0,
                        help="seconds after which the oracle counts as never finishing (an S-RANDOM it cannot place)")
    parser.add_argument("--tolerance", type=float, default=1e-3, help="gauge value tolerance (BMZ uses f32)")
    args = parser.parse_args()
    modes = keymodes(Path(args.openlr2))
    oracle = Path(args.oracle).resolve()
    out_dir = Path(args.output).resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    plays = []
    for line in (Path(args.results) / "results.jsonl").open(encoding="utf-8"):
        r = json.loads(line)
        if r["status"] in ("match", "judgement_sequence_mismatch", "mismatch"):
            plays.append(r)
    # BMZ side: one runner process for every play.
    requests = []
    for r in plays:
        r["bmz_path"] = out_dir / f"{r['profile']}-{r['md5']}.bmz.csv"
        requests.append(json.dumps({"chart_path": r["chart_path"], "replay_path": r["replay_path"],
                                    "md5": r["md5"], "oracle_output_path": str(r["bmz_path"])}))
    runner = subprocess.run([args.runner], input=("\n".join(requests) + "\n").encode("utf-8"),
                            capture_output=True, timeout=7200)
    runner_results = runner.stdout.decode("utf-8", "replace").splitlines()
    rows = []
    for r, runner_line in zip(plays, runner_results):
        replay = Path(r["replay_path"]).read_bytes()
        keymode = modes.get((r["md5"].lower(), Path(os.path.abspath(r["chart_path"]))))
        runner_result = json.loads(runner_line)
        row = {"md5": r["md5"], "title": r.get("title"), "keymode": keymode, "notes": r.get("chart_notes")}
        if keymode is None or (keymode == 9 and any(
                ms == 0 and op in (103, 153) and value >= 3 for ms, op, value in records(replay))):
            row.update(status="unsupported", reason="missing chart mode" if keymode is None else "9K S-RANDOM")
            rows.append(row)
            print(json.dumps(row, ensure_ascii=False), flush=True)
            continue
        try:
            proc = subprocess.run([str(oracle)], input=oracle_input(r["chart_path"], replay, keymode).encode("utf-8"),
                                  capture_output=True, cwd=oracle.parent, timeout=args.hang_timeout)
        except subprocess.TimeoutExpired:
            # OpenLR2 never finishes its S-RANDOM placement of this chart; BMZ must have known.
            hung_ok = runner_result.get("status") == "would_not_terminate"
            row.update(status="wont_terminate" if hung_ok else "differs",
                       reason=f"the oracle gives no result in {args.hang_timeout} s; "
                              f"BMZ says {runner_result.get('status')}")
            rows.append(row)
            print(json.dumps(row, ensure_ascii=False), flush=True)
            continue
        oracle_lines = proc.stdout.decode("utf-8", "replace").splitlines()
        (out_dir / f"{r['profile']}-{r['md5']}.oracle.csv").write_text("\n".join(oracle_lines), encoding="utf-8")
        if runner_result.get("status") == "would_not_terminate":
            row.update(status="differs", reason="BMZ says would_not_terminate but the oracle finished")
        elif runner_result.get("status") == "unsupported_or_error" or not r["bmz_path"].is_file():
            row.update(status="unsupported", reason=runner_result.get("reason"))
        else:
            o, b = parse(oracle_lines), parse(r["bmz_path"].read_text(encoding="utf-8").splitlines())
            diff = compare(o, b, args.tolerance)
            recorded = [v for _, op, v in records(replay) if op in (210, 211)]
            row.update(status="equal" if diff["equal"] else "differs", oracle_end=o["E"], bmz_end=b["E"],
                       oracle_vs_recorded=[j for _, _, j in o["J"]] == recorded, **diff)
        rows.append(row)
        print(json.dumps(row, ensure_ascii=False), flush=True)
    summary = {
        "plays": len(rows),
        "equal": sum(r["status"] == "equal" for r in rows),
        "differs": sum(r["status"] == "differs" for r in rows),
        "wont_terminate": sum(r["status"] == "wont_terminate" for r in rows),
        "unsupported": sum(r["status"] == "unsupported" for r in rows),
        "judgements_equal": sum(r.get("judgements", 0) is None for r in rows),
        "mines_equal": sum(r.get("mines", 0) is None for r in rows),
        "state_equal": sum(r.get("state", 0) is None for r in rows),
        "closing_equal": sum(r.get("closing", 0) is None for r in rows),
        "submission_equal": sum(r.get("submission", 0) is None for r in rows),
        "closed_plays": sum(bool(r.get("oracle_end")) and r["oracle_end"][1] == "closed" for r in rows),
        "max_gauge_abs_diff": [max((r.get("gauge_max_abs_diff") or [0] * 4)[i] for r in rows) for i in range(4)],
        "tolerance": args.tolerance,
        "oracle_equals_recorded": sum(bool(r.get("oracle_vs_recorded")) for r in rows),
    }
    (out_dir / "results.jsonl").write_text("\n".join(json.dumps(r, ensure_ascii=False) for r in rows), encoding="utf-8")
    (out_dir / "summary.json").write_text(json.dumps(summary, indent=2), encoding="utf-8")
    print(json.dumps(summary))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
