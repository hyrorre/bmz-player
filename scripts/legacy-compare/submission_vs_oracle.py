"""The LR2 IR submission values BMZ sends vs what OpenLR2 has for the same play.

`fuzz.py --parity <set>` writes one shard of cases and bmz-player's ignored test
`export_lr2_ir_parity_submissions` plays them in BMZ and writes what BMZ would submit.
This script gives the same charts and key edges to the OpenLR2 oracle and compares:

    submission_vs_oracle.py run --cases <shard> --bmz <shard>/bmz.jsonl --oracle <exe>
    submission_vs_oracle.py run --cases <B1 shard> --oracle <exe> --runner <legacy_compare>
    submission_vs_oracle.py report <shard> [<shard> ...]

`run` writes `<shard>/results.jsonl` and prints the report of that shard. A case is
`equal`, `known` (a difference of a shape listed in KNOWN), `diff` or `excluded`.
"""

import argparse
import csv
import hashlib
import json
import subprocess
import sys
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from fuzz import ARRANGE_NAMES, GAUGE_SETTINGS, OracleHang, mirrored_edges, run_oracle  # noqa: E402
from loader_vs_oracle import bmz_view, compare, oracle_view  # noqa: E402

# clearType of OpenLR2 for each lamp BMZ can send with the LR2 rule.
LAMPS = {"NoPlay": 0, "Failed": 1, "Easy": 2, "Normal": 3, "Hard": 4, "FullCombo": 5, "Perfect": 5, "Max": 5}
# OPTION_GAUGE_* and the name BMZ sends for it.
GAUGE_NAMES = ("GROOVE", "HARD", "DEATH", "EASY", "PATTACK", "GATTACK")
BMZ_GAUGE_OF = {0: "Normal", 1: "Hard", 2: "Hazard", 3: "Easy"}
JUDGES = ("pgreat", "great", "good", "bad")

# Differences that are expected from the source of both programs. A case is `known` when every
# differing item is covered by a shape it has.
KNOWN = {
    # D-2: OpenLR2 CheckClear (v261101 LR2_statplay.cpp 163-192) gives FULL COMBO for
    # max_combo == totalnotes whatever the gauge; BMZ keeps a closed play (PlayState::Failed)
    # FAILED (score.rs compute_clear_type_for_rule, test o12_1e_to_g).
    "d2_full_combo_closed": {"clear"},
    # D-4: with note_current > totalnotes, OpenLR2's minbp (LR2_statplay.cpp 995-999) adds a
    # negative number of remaining notes; BMZ adds none.
    "d4_more_processed_than_total": {"min_bp", "min_cb"},
    # A press at offset 0 ms is FAST in BMZ (score.rs `ScoreState::apply`) and late in OpenLR2
    # (v261101 Scene04_Play.cpp, `isFast = offset < 0`); an LN end takes its head's side. Only the
    # split differs, and only from BMZ's fast to OpenLR2's late (checked in `compare_values`).
    "zero_offset_is_fast_in_bmz": {"fast_slow_zero_offset"},
}


def read_shard(folder: Path) -> tuple[list[dict], dict]:
    with (folder / "manifest.csv").open(encoding="utf-8", newline="") as handle:
        rows = list(csv.DictReader(handle))
    requests = {}
    for line in (folder / "cases.jsonl").read_text(encoding="utf-8").splitlines():
        request = json.loads(line)
        requests[request["id"]] = request
    return rows, requests


def polled_edges(edges: list) -> list:
    """The edges as OpenLR2's input layer would see them. It reads each key once a poll
    (v261101 En_input.cpp), and the two directions of a turntable are one key state, so a scratch
    released and pressed again within one millisecond is just the new press (a new press in the
    other direction) and no release. The oracle passes every edge to ProcNoteOnTiming, so the
    release is taken out here, as BMZ's `legacy_scratch_edges` does.
    """
    pressed = {(ms, lane) for ms, lane, press in edges if press and lane in (0, 10)}
    released_last = {(ms, lane) for ms, lane, press in {(e[0], e[1]): e for e in edges}.values() if not press}
    return [e for e in edges if e[2] or (e[0], e[1]) not in pressed or (e[0], e[1]) in released_last]


def oracle_play(args, row: dict, request: dict, arrange: str, arrange_2p: str, seed: int, gauge: int,
                gas: bool, ghostbattle: bool = False) -> dict:
    stop = request.get("stop_ms") or request.get("exit_ms")
    lines = [f"chart {request['chart']}", f"keymode {row['keymode']}",
             f"random {ARRANGE_NAMES.index(arrange)} {ARRANGE_NAMES.index(arrange_2p)}", f"seed {seed}",
             f"gauge {gauge}", "lr2ir 1"]
    if gas:
        lines.append("gas 1")
    if ghostbattle:
        lines.append("ghostbattle 1")
    if stop:
        lines.append(f"stop {stop}")
    lines += [f"e {ms} {lane} {press}" for ms, lane, press in polled_edges(request["edges"])]
    out: dict = {"H": {}, "R": {}, "S": None, "E": None}
    for line in run_oracle(Path(args.oracle).resolve(), "\n".join(lines) + "\n", args.hang_timeout):
        f = line.split(",")
        if f[0] == "H":
            out["H"][f[1]] = f[2]
        elif f[0] == "S":
            out["S"] = [float(x) for x in f[2:8]]
        elif f[0] == "E":
            out["E"] = f[2]
        elif f[0] == "R" and f[1] in ("lr2ir", "total", "hp", "save", "mines", "gas"):
            out["R"][f[1]] = [float(x) if f[1] == "hp" else int(float(x)) for x in f[2:]]
    names = ("clear", "ex", "pg", "gr", "gd", "bd", "pr", "maxcombo", "minbp", "totalnotes", "note_current")
    out.update(zip(names, out["R"]["lr2ir"]))
    return out


def saved_by_openlr2(submission: dict) -> bool:
    """OpenLR2's condition for saving a play, on the values BMZ sends (only compared, Q3)."""
    result = submission["result"]
    judges = result["judges"]
    good_or_better = sum(judges[side][name] for side in ("fast", "slow") for name in JUDGES[:3])
    return (result.get("pass_notes") or 0) != 0 and good_or_better != 0


def compare_values(bmz: dict, o: dict, gas: bool) -> list[list]:
    """[item, BMZ value, OpenLR2 value] for every difference."""
    result = bmz["submission"]["result"]
    fast, slow = result["judges"]["fast"], result["judges"]["slow"]
    epg, lpg, egr, lgr, egd, lgd, ebd, lbd, epr, lpr, cb = o["R"]["total"][:11]
    both = {name: fast[name] + slow[name] for name in fast}
    mines = o["R"]["mines"][0]
    total, processed = o["totalnotes"], o["note_current"]
    items = [
        ("ex_score", result["ex_score"], o["ex"]),
        ("pgreat", both["pgreat"], o["pg"]), ("great", both["great"], o["gr"]),
        ("good", both["good"], o["gd"]), ("bad", both["bad"], o["bd"]),
        ("fast_slow", [fast[n] for n in JUDGES] + [slow[n] for n in JUDGES],
         [epg, egr, egd, ebd, lpg, lgr, lgd, lbd]),
        ("poor", both["poor"], lpr),
        ("empty_poor", both["empty_poor"], epr + mines),
        ("poor_total", both["poor"] + both["empty_poor"], o["pr"]),
        ("min_bp", result["min_bp"], o["minbp"]),
        ("min_cb", result["min_cb"], cb + max(total - processed, 0)),
        ("max_combo", result["max_combo"], o["maxcombo"]),
        ("notes", result["notes"], total),
        ("pass_notes", result.get("pass_notes"), min(processed, total)),
        ("saved", saved_by_openlr2(bmz["submission"]), bool(o["R"]["save"][0])),
        ("closed", bmz["state"] == "Failed" and not bmz["manually_stopped"], o["E"] == "closed"),
    ]
    if not gas:
        items.append(("clear", LAMPS.get(bmz["sent_clear"], -1), o["clear"]))
        items.append(("gauge", bmz["submission"]["rule"]["gauge"], BMZ_GAUGE_OF[o["R"]["gas"][0]]))
    diffs = [list(item) for item in items if item[1] != item[2]]
    for item in diffs:
        if item[0] == "fast_slow":
            moved = [b - o_ for b, o_ in zip(item[1][:4], item[2][:4])]
            if all(n >= 0 for n in moved) and [b + n for b, n in zip(item[1][4:], moved)] == item[2][4:]:
                item[0] = "fast_slow_zero_offset"
    # The gauges at the end of play, before OpenLR2 zeroes them for the notes left.
    values = {g["type"]: g["value"] for g in bmz["gauges"]}
    for index, name in BMZ_GAUGE_OF.items():
        expected = o["S"][index]
        # BMZ shows a survival gauge below 2 as 0; OpenLR2 keeps the HP and closes the play.
        if name in ("Hard", "Hazard") and expected < 2.0:
            expected = 0.0
        if name in values and abs(values[name] - expected) > 1e-3:
            diffs.append([f"gauge_value_{GAUGE_NAMES[index]}", values[name], expected])
    return diffs


def classify(diffs: list, o: dict, row: dict) -> tuple[str, str]:
    if not diffs:
        return "equal", ""
    shapes = []
    if any(item[0] == "fast_slow_zero_offset" for item in diffs):
        shapes.append("zero_offset_is_fast_in_bmz")
    if o["clear"] == 5 and o["E"] == "closed":
        shapes.append("d2_full_combo_closed")
    if o["note_current"] > o["totalnotes"]:
        shapes.append("d4_more_processed_than_total")
    covered = set().union(*(KNOWN[s] for s in shapes)) if shapes else set()
    if all(item[0] in covered for item in diffs):
        return "known", " ".join(shapes)
    # OpenLR2 judges the empty buffer slots after a lane of only mines (README).
    if row.get("mine_only_lanes"):
        return "known", "mine_only_lane"
    return "diff", ""


def category(row: dict, o: dict) -> str:
    left = o["note_current"] < o["totalnotes"]
    if o["E"] == "closed":
        return "closed"
    if o["E"] == "stopped" and left:
        return "stopped" if o["R"]["save"][0] else "stopped_not_saved"
    if o["E"] == "stopped" and row.get("end_kind") == "exit":
        return "exit_after_all_notes"
    if o["clear"] == 5:
        return "full_combo"
    return "completed_clear" if o["clear"] >= 2 else "completed_below_border"


def mine_state(row: dict, o: dict) -> str:
    if o["R"]["mines"][0]:
        return "hit"
    return "present_not_hit" if row.get("mine_chart") == "1" else "none"


def without_session(output: dict) -> dict:
    """An export without what differs between a G-BATTLE and a normal play by construction."""
    out = json.loads(json.dumps({k: output[k] for k in ("submission", "sent_clear", "state", "gauges")}))
    options = out["submission"].get("play_options", {})
    # BMZ draws a new seed of its own in each run; LR2's seed is compared through lr2_seed.
    for key in ("random_seed", "seed"):
        options.pop(key, None)
    kaleid = options.get("kaleid", {})
    kaleid.get("options", {}).pop("session_mode", None)
    return out


def judge_case(args, row: dict, request: dict | None, bmz: dict | None) -> dict:
    keys = ("id", "set", "label", "total_kind", "gauge", "gas", "bottom", "battle_arrange", "replication")
    result = {k: row[k] for k in keys if row.get(k)}
    if row.get("excluded") or request is None:
        return result | {"status": "excluded", "reason": row.get("excluded") or "no request"}
    if bmz is None or "error" in bmz:
        return result | {"status": "excluded", "reason": f"bmz: {(bmz or {}).get('error', 'no output')}"}
    name = row["set"]
    gas = name.startswith("C")
    arrange, arrange_2p, seed = row["arrange"], row["arrange_2p"], int(row["lr2_seed"])
    if name == "D":
        if "solo" in bmz:
            result["same_as_solo"] = without_session(bmz) == without_session(bmz["solo"])
        # What was applied to the own side is what OpenLR2 is given.
        arrange, arrange_2p = bmz["arrange"], "Normal"
        seed = bmz["lr2_seed"] if bmz["lr2_seed"] is not None else seed
        # RIVALCHART MIRROR of a RANDOM is BMZ's own option: it mirrors the lanes OpenLR2
        # places. OpenLR2 gets the placement as it is and the presses mirrored back.
        # NORMAL and MIRROR are sent as each other, which OpenLR2 can place by itself.
        if row.get("replication") == "RIVALCHART MIRROR" and arrange == "Random":
            edges = sorted(mirrored_edges(request["edges"], int(row["keymode"])), key=lambda e: (e[0], e[2]))
            request = request | {"edges": edges}
        if arrange not in ARRANGE_NAMES or (arrange == "SRandom" and bmz["s_random_scheme"] != "openlr2_v1"):
            return result | {"status": "excluded", "reason": "bmz_own_arrangement"}
    if name.startswith("C") and row.get("oracle_gauges"):
        gauges = [int(x) for x in row["oracle_gauges"].split()]
    elif row["gauge"] == "AutoShift":
        gauges = [2, 1]
    else:
        gauges = [GAUGE_SETTINGS[row["gauge"]]]
    modes = [False, True] if name == "D" else [False]
    diffs, o = [], None
    for gauge in gauges:
        for ghostbattle in modes:
            try:
                play = oracle_play(args, row, request, arrange, arrange_2p, seed, gauge, gas, ghostbattle)
            except OracleHang:
                return result | {"status": "excluded", "reason": "oracle_hang"}
            except Exception as error:  # noqa: BLE001
                return result | {"status": "excluded", "reason": f"oracle: {error}"}
            o = o or play
            for item in compare_values(bmz, play, gas):
                if item not in diffs:
                    diffs.append(item)
            if gas:
                lamp = LAMPS.get(bmz["sent_clear"], -1)
                relation = "equal" if lamp == play["clear"] else "lower" if lamp < play["clear"] else "higher"
                result.setdefault("lamps", []).append(relation)
                if relation == "higher" or (relation == "lower" and name in ("C1", "C2")):
                    diffs.append(["clear", lamp, play["clear"]])
    if gas:
        chosen = o["R"]["gas"][2]
        border = 80.0 if chosen in (0, 3) else 2.0
        result["openlr2_gauge"] = GAUGE_NAMES[chosen] if o["R"]["hp"][chosen] >= border else "none"
        result["bmz_gauge"] = bmz["submission"]["rule"]["gauge"]
        qualified = {g["type"]: g["qualified"] for g in bmz["gauges"]}
        if qualified.get("ExHard") and not qualified.get("Hard"):
            diffs.append(["exhard_without_hard", True, False])
        if bmz["submission"]["result"]["clear"] == "AssistEasy" and o["clear"] != 1:
            diffs.append(["assist_easy_but_not_failed", "AssistEasy", o["clear"]])
    status, reason = classify(diffs, o, row)
    if result.get("same_as_solo") is False:
        status, reason = "diff", "differs without the opponent"
        diffs.append(["same_as_solo", False, True])
    if status == "diff" and bmz.get("lr2_undefined"):
        # OpenLR2 read past a lane buffer, as in fuzz.py: its result is not defined.
        status, reason = "excluded", "oracle_undefined"
    result.update(status=status, reason=reason, diffs=diffs, category=category(row, o), mine=mine_state(row, o),
                  openlr2_total=o["H"].get("total_from_groove"),
                  chart_total=bmz["submission"]["chart"].get("total"))
    return result


def judge_load(args, row: dict, request: dict, dump: dict) -> dict:
    """B1: what both programs load, as loader_vs_oracle.py compares it."""
    result = {k: row[k] for k in ("id", "set", "label", "total_kind", "total_lines") if row.get(k)}
    text = f"chart {request['chart']}\nkeymode {row['keymode']}\nseed 1\ngauge 0\nobjects 1\nlr2ir 1\nend 0\n"
    try:
        o = oracle_view(run_oracle(Path(args.oracle).resolve(), text, args.hang_timeout))
    except Exception as error:  # noqa: BLE001
        return result | {"status": "excluded", "reason": f"oracle: {error}"}
    if dump["status"].get("status") != "dumped":
        return result | {"status": "excluded", "reason": f"bmz: {dump['status']}"}
    diffs = compare(o, bmz_view(dump["path"]))
    return result | {"status": "diff" if diffs else "equal", "diffs": diffs,
                     "openlr2_total": o["header"].get("total_from_groove")}


def run(args) -> list[dict]:
    folder = Path(args.cases).resolve()
    rows, requests = read_shard(folder)
    if rows and rows[0]["set"] == "B1":
        if not args.runner:
            raise SystemExit("B1 needs --runner")
        lines = [json.dumps({"chart_path": r["chart"], "replay_path": "", "seed": 1,
                             "md5": hashlib.md5(Path(r["chart"]).read_bytes()).hexdigest(),
                             "dump_path": r["chart"][:-4] + ".bmz-load.csv"}) for r in requests.values()]
        proc = subprocess.run([str(Path(args.runner).resolve())], input=("\n".join(lines) + "\n").encode("utf-8"),
                              capture_output=True, check=True, timeout=36000)
        statuses = [json.loads(x) for x in proc.stdout.decode("utf-8").splitlines()]
        dumps = {r["id"]: {"status": s, "path": Path(r["chart"][:-4] + ".bmz-load.csv")}
                 for r, s in zip(requests.values(), statuses)}
        with ThreadPoolExecutor(args.jobs) as pool:
            results = list(pool.map(lambda row: judge_load(args, row, requests[row["id"]], dumps[row["id"]]), rows))
    else:
        if not args.bmz:
            raise SystemExit("--bmz is required")
        exports = {}
        for line in Path(args.bmz).read_text(encoding="utf-8").splitlines():
            export = json.loads(line)
            exports[export["id"]] = export
        with ThreadPoolExecutor(args.jobs) as pool:
            results = list(pool.map(
                lambda row: judge_case(args, row, requests.get(row["id"]), exports.get(row["id"])), rows))
    (folder / "results.jsonl").write_text("".join(json.dumps(r) + "\n" for r in results), encoding="utf-8")
    return results


STATUSES = ("equal", "known", "diff", "excluded")


def table(title: str, results: list[dict], row_key, column_key=None) -> None:
    """One line per row value: the counts by column value, then by status."""
    rows: dict = {}
    for r in results:
        rows.setdefault(row_key(r), []).append(r)
    columns = sorted({column_key(r) for r in results}) if column_key else []
    print(f"\n## {title}\n")
    print("| " + " | ".join(["", *columns, "cases", *STATUSES]) + " |")
    print("|---" + "|---:" * (len(columns) + 1 + len(STATUSES)) + "|")
    for name, items in sorted(rows.items()):
        by_column = Counter(map(column_key, items)) if column_key else Counter()
        by_status = Counter(r["status"] for r in items)
        cells = [by_column[c] for c in columns] + [len(items)] + [by_status[s] for s in STATUSES]
        print(f"| {name} | " + " | ".join(map(str, cells)) + " |")


def report(results: list[dict]) -> None:
    by_set: dict = {}
    for r in results:
        by_set.setdefault(r["set"], []).append(r)
    for name, items in by_set.items():
        print(f"\n# Set {name}: {len(items)} cases")
        print(json.dumps(Counter(r["status"] for r in items)))
        reasons = Counter(f"{r['status']}: {r['reason']}" for r in items if r.get("reason"))
        if reasons:
            print(json.dumps(reasons, ensure_ascii=False))
        judged = [r for r in items if "category" in r]
        if name == "B1":
            table("TOTAL writing", items, lambda r: r["total_kind"])
        elif name.startswith("C") and judged:
            table("OpenLR2 result gauge x BMZ result gauge", judged, lambda r: r["openlr2_gauge"],
                  lambda r: r["bmz_gauge"])
            print("\nlamps (BMZ against OpenLR2):", json.dumps(Counter(x for r in judged for x in r["lamps"])))
        elif name == "D":
            table("opponent x CHART REPLICATION", items, lambda r: f"{r['battle_arrange']} x {r['replication']}",
                  lambda r: {True: "same_as_solo", False: "differs_from_solo"}.get(r.get("same_as_solo"), "-"))
        elif judged:
            table("end of play x mines", judged, lambda r: r["category"], lambda r: r["mine"])
            table("gauge x end of play", judged, lambda r: r["gauge"], lambda r: r["category"])
        if name == "B2" and judged:
            used = Counter((r["total_kind"], r["openlr2_total"], r["chart_total"]) for r in judged)
            print("\nTOTAL: kind, OpenLR2 uses, chart.total sent (not compared, D-7), cases")
            for (kind, openlr2, chart), count in sorted(used.items(), key=str)[:60]:
                print(f"  {kind}, {openlr2}, {chart}, {count}")
        differing = [r for r in items if r["status"] == "diff"]
        if differing:
            print(f"\ndiffering items: {json.dumps(Counter(str(d[0] if isinstance(d, list) else d.split()[0]) for r in differing for d in r['diffs']))}")
            for r in differing[:20]:
                print(f"  {r['id']} {r.get('label', '')} {r['reason']} {r['diffs'][:4]}")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    one = commands.add_parser("run")
    one.add_argument("--cases", required=True, help="the folder fuzz.py --parity wrote")
    one.add_argument("--bmz", help="what BMZ's export test wrote")
    one.add_argument("--oracle", required=True)
    one.add_argument("--runner", help="legacy_compare, for set B1")
    one.add_argument("--jobs", type=int, default=4)
    one.add_argument("--hang-timeout", type=float, default=30.0)
    many = commands.add_parser("report")
    many.add_argument("folders", nargs="+")
    args = parser.parse_args()
    if args.command == "run":
        report(run(args))
    else:
        results = []
        for folder in args.folders:
            text = (Path(folder) / "results.jsonl").read_text(encoding="utf-8")
            results += [json.loads(line) for line in text.splitlines()]
        report(results)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
