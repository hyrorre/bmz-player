"""Compare what BMZ LR2 and OpenLR2 load from each chart in the library.

For every SP/DP chart in OpenLR2's song.db (or a random sample), the OpenLR2
oracle (`end 0`: load only) and the BMZ runner (`dump_path`) load the chart with
the NORMAL arrangement and the same LR2 random seed. Compared:
- key mode (song.db), total notes, judge widths (PGREAT..EMPTY POOR) and the GROOVE / HARD / DEATH /
  EASY damage tables (exact doubles; they also depend on the int TOTAL)
- every note, LN and mine per lane: time floored to µs, LN end, mine damage
- the time of every BGM, BGA, BPM and STOP event: each must be the time of an
  OpenLR2 object of the same kind (BMZ may drop an object, e.g. one without a
  #WAV, but must not move one). BMZ's #BMP00 POOR layer at 0 has no object.
- the BPM after each BMZ BPM change: the last entry at or before that time of
  LR2's BPM timeline, which LR2 builds in the loader's clock order. Two BPM
  objects at one time must leave the BPM LR2 ends with.

With `--config` the chart is loaded with a placement option (S-RANDOM, with
`randSC` and the DP flip) and every seed of `--lr2-seed`. Then the notes of a lane
are compared in order, and the exact double milliseconds of each note start too.
OpenLR2's S-RANDOM loop does not end for some charts and seeds: the oracle is then killed
after `--hang-timeout` seconds (`oracle_hang`), which must be the charts the BMZ runner
reports as `would_not_terminate` (`wont_terminate`; any other pairing is `differs`).
"""

import argparse
import bisect
import json
import os
import math
import random
import shutil
import sqlite3
import subprocess
import tempfile
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

MODES = (5, 7, 9, 10, 14)


def charts(openlr2: Path) -> list[dict]:
    uri = (openlr2 / "LR2files/Database/song.db").resolve().as_uri() + "?mode=ro"
    with sqlite3.connect(uri, uri=True) as db:
        rows = db.execute("SELECT hash, path, mode, title FROM song").fetchall()
    return [{"md5": h.lower(), "path": p, "keymode": int(m), "title": t}
            for h, p, m, t in rows if int(m) in MODES and len(h) == 32]


class OracleHang(Exception):
    """The oracle did not finish loading (OpenLR2's S-RANDOM loop does not end)."""


def run_oracle(oracle: Path, chart: dict, seed: int, config: tuple = (0, 0, 0, 0, 0),
               hang_timeout: float | None = None) -> list[str]:
    arrange, arrange_2p, randsc, randsc_2p, dpflip = config
    text = (f"chart {chart['path']}\nkeymode {chart['keymode']}\nrandom {arrange} {arrange_2p}\n"
            f"randsc {randsc} {randsc_2p}\ndpflip {dpflip}\nseed {seed}\ngauge 0\nobjects 1\nend 0\n")
    try:
        proc = subprocess.run([str(oracle)], input=text.encode("utf-8"), capture_output=True,
                              cwd=oracle.parent, timeout=hang_timeout or 300)
    except subprocess.TimeoutExpired as error:
        if hang_timeout:
            raise OracleHang(f"no result in {hang_timeout} s") from error
        raise
    if proc.returncode != 0:
        raise RuntimeError(proc.stderr.decode("utf-8", "replace")[:300])
    return proc.stdout.decode("utf-8", "replace").splitlines()


# OpenLR2 op -> event kind; extended BPM (8) is a BPM change like 3, and
# OpenLR2 keeps a POOR image object (6) as 106 after loading.
EVENT_OPS = {1: 1, 3: 3, 4: 4, 6: 6, 106: 6, 7: 7, 8: 3, 9: 9}


def oracle_view(lines: list[str]) -> dict:
    header, notes, events, bpm_timeline = {}, {}, {}, []
    ordered, exact = {}, {}
    for line in lines:
        f = line.split(",")
        if f[0] == "H":
            header[f[1]] = f[2]
        elif f[0] == "T" and float(f[2]) != 0 and math.isfinite(float(f[3])):
            # A STOP adds a BPM 0 entry at its start and one with the BPM at its
            # end; STOPs are compared as events, so only BPMs are kept here. A
            # chart without #BPM has entries at an infinite time.
            bpm_timeline.append((math.floor(float(f[3]) * 1000), float(f[2])))
        elif f[0] == "O":
            kind = EVENT_OPS.get(int(f[2]))
            if kind is not None:
                events.setdefault(kind, []).append(math.floor(float(f[3]) * 1000))
        elif f[0] == "N":
            lane, rt, ln, mine = int(f[1]), float(f[3]), float(f[4]), int(f[5])
            end = math.floor(ln * 1000) if ln > rt else -1
            # ProcNoteOnTiming plays realTiming < realTiming_ln as a long note,
            # even a mine (one before -1 ms), so its damage is never used.
            mine = mine if mine > 0 and end == -1 else -1
            notes.setdefault(lane, []).append((math.floor(rt * 1000), end, mine))
            exact.setdefault(lane, []).append(rt)
    return {"header": header, "notes": {k: sorted(v) for k, v in notes.items()}, "events": events,
            "bpm_timeline": bpm_timeline,
            "ordered": {k: list(v) for k, v in notes.items()}, "exact": exact}


def bmz_view(path: Path) -> dict:
    header, notes, events, bpms = {}, {}, {}, []
    exact = {}
    for line in path.read_text(encoding="utf-8").splitlines():
        f = line.split(",")
        if f[0] == "H":
            header[f[1]] = f[2]
        elif f[0] == "N":
            notes.setdefault(int(f[1]), []).append((int(f[2]), int(f[3]), int(f[4])))
            if len(f) > 5:
                exact.setdefault(int(f[1]), []).append(float(f[5]))
        elif f[0] == "E":
            events.setdefault(int(f[1]), []).append(int(f[2]))
            if int(f[1]) == 3:
                bpms.append((int(f[2]), float(f[3])))
    return {"header": header, "notes": {k: sorted(v) for k, v in notes.items()}, "events": events,
            "bpms": bpms, "ordered": {k: list(v) for k, v in notes.items()}, "exact": exact}


EVENT_NAMES = {1: "bgm", 3: "bpm", 4: "bga_base", 6: "bga_poor", 7: "bga_layer", 9: "stop"}


def compare_events(o: dict, b: dict) -> list[str]:
    """Every BMZ event time must be an unused OpenLR2 object time of its kind."""
    diffs = []
    for kind, times in sorted(b.get("events", {}).items()):
        left = Counter(o.get("events", {}).get(kind, []))
        moved = []
        for t in sorted(times):
            if left[t] > 0:
                left[t] -= 1
            elif kind == 6 and t == 0:
                # BMZ's #BMP00 POOR image from the start; LR2 shows it without an object.
                continue
            else:
                moved.append(t)
        if moved:
            diffs.append(f"events {EVENT_NAMES[kind]}: {len(moved)} of {len(times)} at no OpenLR2 time, "
                         f"first {moved[0]}")
    return diffs


def compare_bpms(o: dict, b: dict) -> list[str]:
    """After each BMZ BPM change, BMZ plays the BPM LR2's timeline has then."""
    timeline = o.get("bpm_timeline", [])
    times = [t for t, _ in timeline]
    # BMZ's BPM after the last of its changes at each time, in event order.
    after: dict = {}
    for t, bpm in b.get("bpms", []):
        after[t] = bpm
    wrong = []
    for t, bpm in sorted(after.items()):
        index = bisect.bisect_right(times, t)
        if index and timeline[index - 1][1] != bpm:
            wrong.append((t, bpm, timeline[index - 1][1]))
    if not wrong:
        return []
    t, bpm, lr2 = wrong[0]
    return [f"bpm: {len(wrong)} of {len(after)} changes leave another BPM, first at {t}: {bpm} != {lr2}"]


def compare_order(o: dict, b: dict) -> list[str]:
    """The notes of each lane in OpenLR2's order, with the exact double time of each start.

    A lane the placement filled in another order than OpenLR2 is a difference even when its notes
    are the same set. The exact times are the doubles OpenLR2 stores (`realTiming`).
    """
    diffs = []
    for lane in sorted(set(o["ordered"]) | set(b["ordered"])):
        on, bn = o["ordered"].get(lane, []), b["ordered"].get(lane, [])
        if on != bn:
            first = next((i for i, (x, y) in enumerate(zip(on, bn)) if x != y), min(len(on), len(bn)))
            diffs.append(f"order lane {lane}: {len(on)} vs {len(bn)} objects, first diff #{first}: "
                         f"{on[first] if first < len(on) else None} != {bn[first] if first < len(bn) else None}")
            continue
        oe, be = o["exact"].get(lane, []), b["exact"].get(lane, [])
        if be and oe != be:
            first = next((i for i, (x, y) in enumerate(zip(oe, be)) if x != y), min(len(oe), len(be)))
            diffs.append(f"exact lane {lane}: first diff #{first}: "
                         f"{oe[first] if first < len(oe) else None!r} != {be[first] if first < len(be) else None!r}")
        elif not be and oe:
            diffs.append(f"exact lane {lane}: the BMZ dump has no exact times")
    return diffs


def compare(o: dict, b: dict) -> list[str]:
    diffs = []
    no_notes = o["header"].get("totalnotes") == b["header"].get("totalnotes") == "0"
    if o["header"].get("totalnotes") != b["header"].get("totalnotes"):
        diffs.append(f"totalnotes {o['header'].get('totalnotes')} != {b['header'].get('totalnotes')}")
    # LR2 sets judge widths and damage only for a chart with notes; a chart of
    # only mines or BGM still has its objects compared.
    for j in range(1, 6) if not no_notes else ():
        key = f"judgetime{j}"
        if o["header"].get(key) != b["header"].get(key):
            diffs.append(f"{key} {o['header'].get(key)} != {b['header'].get(key)}")
    for g in range(4) if not no_notes else ():
        for j in range(6):
            key = f"damage{g}_{j}"
            ov, bv = o["header"].get(key), b["header"].get(key)
            if ov is None and bv is None:
                continue
            if ov is None or bv is None or float(ov) != float(bv):
                diffs.append(f"{key} {ov} != {bv}")
                break
    for lane in sorted(set(o["notes"]) | set(b["notes"])):
        on, bn = o["notes"].get(lane, []), b["notes"].get(lane, [])
        if on != bn:
            first = next((i for i, (x, y) in enumerate(zip(on, bn)) if x != y), min(len(on), len(bn)))
            diffs.append(f"lane {lane}: {len(on)} vs {len(bn)} objects, first diff #{first}: "
                         f"{on[first] if first < len(on) else None} != {bn[first] if first < len(bn) else None}")
    return diffs


def parse_config(text: str) -> tuple:
    """`P1,P2[,randSC1,randSC2[,flip]]`: OPENLR2 OPTION_RANDOM_* of each side (0 NORMAL, 1 MIRROR,
    2 RANDOM, 3 S-RANDOM), `randSC` of each side and the DP flip."""
    values = [int(v) for v in text.split(",")]
    values += [0] * (5 - len(values))
    return tuple(values[:5])


def run_config(args, items: list[dict], config: tuple, seed: int, out_dir: Path) -> dict:
    out_dir.mkdir(parents=True, exist_ok=True)
    oracle = Path(args.oracle).resolve()
    work = Path(tempfile.mkdtemp(prefix="bmz-loader-"))
    placed = config != (0, 0, 0, 0, 0)
    # A DP-only option does not change a single-play chart: it is loaded with the same options anyway.
    # Matching contents with .bms and .pms names can have different key modes.
    items = [dict(c, dump=str(work / f"{i}.bmz.csv")) for i, c in enumerate(items)]

    # BMZ side: one runner process per job, each over a chunk of charts.
    chunks = [items[i::args.jobs] for i in range(args.jobs)]

    def run_runner(chunk: list[dict]) -> list[dict]:
        lines = []
        for c in chunk:
            lines.append(json.dumps({"chart_path": c["path"], "replay_path": "", "md5": c["md5"],
                                     "seed": seed, "dump_path": c["dump"], "arrange": config[0],
                                     "arrange_2p": config[1], "randsc": config[2],
                                     "randsc_2p": config[3], "dpflip": bool(config[4])}))
        proc = subprocess.run([args.runner], input=("\n".join(lines) + "\n").encode("utf-8"),
                              capture_output=True, timeout=36000)
        return [json.loads(x) for x in proc.stdout.decode("utf-8", "replace").splitlines()]

    with ThreadPoolExecutor(args.jobs) as pool:
        for chunk, results in zip(chunks, pool.map(run_runner, chunks)):
            for c, r in zip(chunk, results):
                c["bmz_status"] = r.get("status")
                c["bmz_reason"] = r.get("reason")
            for c in chunk[len(results):]:
                c["bmz_status"], c["bmz_reason"] = "runner_stopped", "the runner ended before this chart"

    def check(c: dict) -> dict:
        row = {"md5": c["md5"], "keymode": c["keymode"], "title": c["title"], "path": c["path"]}
        if c["keymode"] == 9 and max(config[:2]) >= 3:
            return {**row, "status": "unsupported_pms_shuffle"}
        if c.get("bmz_status") == "not_placed":
            # BMZ extension notes and the like: OpenLR2's placement is not run on the chart.
            return {**row, "status": "not_placed"}
        try:
            o = oracle_view(run_oracle(oracle, c, seed, config, args.hang_timeout if placed else None))
        except OracleHang as error:
            # OpenLR2 never finishes its S-RANDOM loop here; BMZ must have known.
            if c.get("bmz_status") == "would_not_terminate":
                return {**row, "status": "wont_terminate"}
            return {**row, "status": "differs", "diffs": [f"oracle hangs ({error}) but BMZ says "
                                                          f"{c.get('bmz_status')} {c.get('bmz_reason')}"]}
        except Exception as error:  # noqa: BLE001
            return {**row, "status": "oracle_error", "reason": str(error)}
        if c.get("bmz_status") == "would_not_terminate":
            return {**row, "status": "differs", "diffs": ["BMZ says would_not_terminate but the oracle finished"]}
        if c.get("bmz_status") != "dumped":
            return {**row, "status": "bmz_error", "reason": c.get("bmz_reason")}
        b = bmz_view(Path(c["dump"]))
        diffs = compare(o, b) + compare_events(o, b) + compare_bpms(o, b)
        if placed:
            diffs += compare_order(o, b)
        # The key mode LR2 stored in song.db, which LR2 must reproduce.
        expected = {5: "K5", 7: "K7", 9: "K9", 10: "K10", 14: "K14"}[c["keymode"]]
        if b["header"].get("keymode") != expected:
            diffs.insert(0, f"keymode {expected} != {b['header'].get('keymode')}")
        return {**row, "status": "equal" if not diffs else "differs", "diffs": diffs[:8]}

    rows = []
    with ThreadPoolExecutor(args.jobs) as pool:
        for row in pool.map(check, items):
            rows.append(row)
    counts: dict = {}
    for r in rows:
        counts[r["status"]] = counts.get(r["status"], 0) + 1
    kinds: dict = {}
    for r in rows:
        for d in r.get("diffs", []):
            k = d.split(" ")[0] if not d.startswith("lane") else "notes"
            kinds[k] = kinds.get(k, 0) + 1
    summary = {"charts": len(rows), "statuses": counts, "difference_kinds": kinds,
               "lr2_seed": seed, "sample": args.sample,
               "config": dict(zip(("arrange", "arrange_2p", "randsc", "randsc_2p", "dpflip"), config))}
    (out_dir / "results.jsonl").write_text("\n".join(json.dumps(r, ensure_ascii=False) for r in rows), encoding="utf-8")
    (out_dir / "summary.json").write_text(json.dumps(summary, indent=2, ensure_ascii=False), encoding="utf-8")
    shutil.rmtree(work, ignore_errors=True)
    return summary


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--oracle", required=True)
    parser.add_argument("--runner", required=True)
    parser.add_argument("--openlr2", default=os.environ.get("OPENLR2_DIR"), required="OPENLR2_DIR" not in os.environ)
    parser.add_argument("--output", required=True)
    parser.add_argument("--sample", type=int, help="random sample size (default: all charts)")
    parser.add_argument("--sample-seed", type=int, default=1)
    parser.add_argument("--lr2-seed", type=int, nargs="+", default=[1],
                        help="LR2 random seed(s); the seed decides #RANDOM and, with --config, the lanes")
    parser.add_argument("--config", action="append",
                        help="placement to load: P1,P2[,randSC1,randSC2[,flip]] (OPTION_RANDOM_* 0..3); "
                             "repeat for several; without it every chart loads as NORMAL")
    parser.add_argument("--keymodes", type=int, nargs="+", default=list(MODES),
                        help="only the charts of these key modes (DP-only configs want 10 14)")
    parser.add_argument("--hang-timeout", type=float, default=30.0,
                        help="seconds after which a placement load of the oracle counts as hung")
    parser.add_argument("--jobs", type=int, default=8)
    parser.add_argument("--only", help="file of chart MD5s to compare (whitespace separated)")
    args = parser.parse_args()
    out_dir = Path(args.output).resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    items = [c for c in charts(Path(args.openlr2)) if Path(c["path"]).is_file() and c["keymode"] in args.keymodes]
    if args.only:
        wanted = set(Path(args.only).read_text(encoding="utf-8").split())
        items = [c for c in items if c["md5"] in wanted]
    if args.sample:
        items = random.Random(args.sample_seed).sample(items, min(args.sample, len(items)))
    if not args.config:
        # The original run: NORMAL, one seed, results straight in the output folder.
        summary = run_config(args, items, (0, 0, 0, 0, 0), args.lr2_seed[0], out_dir)
        print(json.dumps(summary, ensure_ascii=False))
        return 0
    for text in args.config:
        config = parse_config(text)
        for seed in args.lr2_seed:
            name = "-".join(str(v) for v in config) + f"-seed{seed}"
            summary = run_config(args, items, config, seed, out_dir / name)
            print(json.dumps({"run": name, **summary}, ensure_ascii=False), flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
