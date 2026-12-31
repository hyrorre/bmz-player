"""The LR2 IR submission values BMZ sends vs what OpenLR2 has for the same play.

`fuzz.py --parity <set>` writes one shard of cases and bmz-player's ignored test
`export_lr2_ir_parity_submissions` plays them in BMZ and writes what BMZ would submit.
This script gives the same charts and key edges to the OpenLR2 oracle and compares:

    submission_vs_oracle.py run --cases <shard> --bmz <shard>/bmz.jsonl --oracle <exe>
    submission_vs_oracle.py run --cases <B1 shard> --oracle <exe> --runner <legacy_compare>
    submission_vs_oracle.py report <shard> [<shard> ...]

`run` writes `<shard>/results.jsonl` and prints the report of that shard. A case is
`equal`, `known` (a difference of a shape listed in KNOWN, proven on that case), `diff`, `error`
(no comparison was made) or `excluded` (there is nothing to compare with). `run` and `report` exit
with 1 when any case is `diff` or `error`.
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
ALL_JUDGES = (*JUDGES, "poor", "empty_poor")
# The judgement counts an oracle `X` line starts with: (judge, side).
X_COLUMNS = tuple((judge, side) for judge in JUDGES for side in ("fast", "slow")) + (("empty_poor", ""), ("poor", ""))
# The only reasons of `fuzz.py` to leave a case out, and the only export error that does.
UNPLAYABLE = ("oracle_hang", "oracle_unplayable", "no_notes", "over_600_s")
BMZ_UNPLAYABLE = "chart_over_1_hour"
# OPTION_GAUGE_* of the gauges both programs have, with BMZ's rank of them (gauge/state.rs),
# the lamp of a play that ends on them and the HP it takes.
GAUGE_RANK = {3: 1, 0: 2, 1: 3, 2: 5}
GAUGE_LAMP = {3: (2, 80.0), 0: (3, 80.0), 1: (4, 2.0), 2: (4, 2.0)}
BOTTOM_RANK = {"AssistEasy": 0, "Easy": 1, "Normal": 2}
# BMZ's auto shift ranks by gauge name, lowest first (gauge/state.rs `auto_shift_result_rank`).
BMZ_RANKS = ("AssistEasy", "Easy", "Normal", "Hard", "ExHard", "Hazard")

# Differences that are expected from the source of both programs. A case is `known` when every
# differing item is explained by a shape, with the values of that play (`explain`).
KNOWN = {
    # D-4: with note_current > totalnotes, OpenLR2's minbp (LR2_statplay.cpp 995-999) adds a
    # negative number of remaining notes; BMZ adds none.
    "d4_more_processed_than_total": {"min_bp"},
    # A press at offset 0 ms is FAST in BMZ (score.rs `ScoreState::apply`) and late in OpenLR2
    # (v261101 Scene04_Play.cpp, `isFast = offset < 0`); an LN end takes its head's side. Proven
    # from the judgements of both (`compare_events`).
    "zero_offset_is_fast_in_bmz": {"fast_slow_zero_offset"},
    # OpenLR2's gauge auto shift may end on any gauge; BMZ's modes SelectToUnder, HardToGroove,
    # Continue and a raised bottom gauge may not (gauge.rs).
    "gas_mode_limits_the_gauge": {"gas_lamp"},
}


def read_jsonl(path: Path) -> list[dict]:
    items = []
    for number, line in enumerate(path.read_text(encoding="utf-8").split("\n"), 1):
        if not line.strip():
            continue
        try:
            item = json.loads(line)
            item["id"]
        except (ValueError, KeyError, TypeError) as error:
            raise SystemExit(f"{path}:{number}: broken JSON line ({error!r})") from error
        items.append(item)
    return items


def by_id(path: Path, items: list[dict], known: set | None = None) -> dict:
    out: dict = {}
    for item in items:
        if item["id"] in out:
            raise SystemExit(f"{path}: duplicate id {item['id']}")
        if known is not None and item["id"] not in known:
            raise SystemExit(f"{path}: id {item['id']} is not in the manifest")
        out[item["id"]] = item
    return out


def read_shard(folder: Path) -> tuple[list[dict], dict]:
    manifest = folder / "manifest.csv"
    with manifest.open(encoding="utf-8", newline="") as handle:
        rows = list(csv.DictReader(handle))
    if not rows:
        raise SystemExit(f"{manifest}: no cases")
    known = set(by_id(manifest, rows))
    cases = folder / "cases.jsonl"
    return rows, by_id(cases, read_jsonl(cases), known)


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
             f"gauge {gauge}", "lr2ir 1", "columns 1"]
    if gas:
        lines.append("gas 1")
    if ghostbattle:
        lines.append("ghostbattle 1")
    if stop:
        lines.append(f"stop {stop}")
    lines += [f"e {ms} {lane} {press}" for ms, lane, press in polled_edges(request["edges"])]
    out: dict = {"H": {}, "R": {}, "S": None, "E": None, "N": [], "X": []}
    for line in run_oracle(Path(args.oracle).resolve(), "\n".join(lines) + "\n", args.hang_timeout):
        f = line.split(",")
        if f[0] == "H":
            out["H"][f[1]] = f[2]
        elif f[0] == "S":
            out["S"] = [float(x) for x in f[2:8]]
        elif f[0] == "E":
            out["E"] = f[2]
        elif f[0] == "N":
            out["N"].append((int(f[1]), float(f[3]), float(f[4]), int(f[5])))
        elif f[0] == "X":
            out["X"].append([int(x) for x in f[1:]])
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


def side_of(judge: str, offset) -> str:
    """The side BMZ counts an event on (score.rs `ScoreState::apply`)."""
    if offset == 0:
        return "fast"
    return "slow" if judge == "poor" or offset > 0 else "fast"


def check_export(bmz: dict) -> str | None:
    """Why BMZ's export does not add up: its events must give the judge counts it submits, and a
    play it does not refuse must have neither FREQ nor CONSTANT, which OpenLR2 is not given."""
    if "judge_events" not in bmz:
        return "no judge_events"
    counts = Counter()
    for ms, lane, judge, offset in bmz["judge_events"]:
        if ms != int(ms) or judge not in ALL_JUDGES or (offset != int(offset) and judge != "poor"):
            return f"judge event not in whole ms: {[ms, lane, judge, offset]}"
        counts[side_of(judge, offset), judge] += 1
    counts["fast", "empty_poor"] += bmz["mine_hits"]
    judges = bmz["submission"]["result"]["judges"]
    for side in ("fast", "slow"):
        for judge in ALL_JUDGES:
            if counts[side, judge] != judges[side][judge]:
                return f"events give {counts[side, judge]} {side} {judge}, submitted {judges[side][judge]}"
    options = bmz["submission"].get("play_options", {})
    if not bmz.get("refusal") and (options.get("freq_semitones", 0) or options.get("constant_used")):
        return "FREQ or CONSTANT in a play that is not refused"
    return None


def oracle_judgements(o: dict) -> Counter:
    """OpenLR2's judgements by (ms, lane, judge, side), from the cumulative `X` lines of a lane."""
    out: Counter = Counter()
    last: dict = {}
    for ms, lane, *values in o["X"]:
        counts = values[: len(X_COLUMNS)]
        for (judge, side), now, before in zip(X_COLUMNS, counts, last.get(lane, [0] * len(X_COLUMNS))):
            if now != before:
                out[int(ms), lane, judge, side] += now - before
        last[lane] = counts
    total = [sum(column) for column in zip(*last.values())] if last else [0] * len(X_COLUMNS)
    if total != o["R"]["total"][: len(X_COLUMNS)]:
        raise ValueError(f"the X lines add up to {total}, R,total is {o['R']['total']}")
    return out


def unbacked_zero_events(events: list, o: dict, edges: list) -> list | None:
    """The first event at offset 0 that OpenLR2's own data does not back. The judgements of a lane
    other than EMPTY POOR take its notes in order. The note of the event must be at a ms at which the
    lane was given a press, and be judged at that very ms or, as a long note, up to the poll after
    its end."""
    pressed = {(ms, lane) for ms, lane, press in edges if press}
    notes: dict = {}
    for lane, head, end, mine in o["N"]:
        if mine <= 0:
            # ProcNoteOnTiming identifies an LN before truncating either time to whole ms.
            last_poll = int(end) + 1 if end > head else int(head)
            notes.setdefault(lane, []).append((int(head), last_poll))
    judged: Counter = Counter()
    for ms, lane, judge, offset in events:
        if judge == "empty_poor":
            continue
        index = judged[lane]
        judged[lane] += 1
        if offset != 0:
            continue
        lane_notes = notes.get(lane, ())
        if index >= len(lane_notes):
            return [ms, lane, judge]
        head, last_poll = lane_notes[index]
        if (head, lane) not in pressed or not head <= ms <= last_poll:
            return [ms, lane, judge]
    return None


def compare_events(events: list, o: dict) -> list | None:
    """The first (ms, lane) at which BMZ's judgements, with offset 0 counted late as OpenLR2 does,
    are not OpenLR2's: [ms, lane, BMZ's, OpenLR2's]."""
    mine: Counter = Counter()
    for ms, lane, judge, offset in events:
        side = "" if judge in ("poor", "empty_poor") else "slow" if offset == 0 else side_of(judge, offset)
        mine[int(ms), lane, judge, side] += 1
    theirs = oracle_judgements(o)
    if mine == theirs:
        return None
    ms, lane = min(key[:2] for key in mine.keys() | theirs.keys() if mine[key] != theirs[key])
    at = lambda counts: sorted(f"{j} {s}".strip() for (m, l, j, s), n in counts.items()
                               if (m, l) == (ms, lane) for _ in range(n))
    return [ms, lane, at(mine), at(theirs)]


def gas_allowed_gauges(mode: str, start: int, bottom: str) -> set:
    """The gauges BMZ's mode may end a play on (gauge.rs `result_gauge`)."""
    rank = GAUGE_RANK[start]
    if mode == "SelectToUnder":
        low = min(rank, BOTTOM_RANK[bottom])
        return {g for g, r in GAUGE_RANK.items() if low <= r <= rank}
    if mode == "HardToGroove":
        return {start, 0} if rank > GAUGE_RANK[0] else {start}
    if mode == "Continue":
        return {start}
    if mode == "BestClear":
        low = min(rank, BOTTOM_RANK[bottom])
        return {g for g, r in GAUGE_RANK.items() if r >= low}
    raise ValueError(f"unknown gauge auto shift {mode}")


def gas_result_gauge(mode: str, start: str, bottom: str, bmz: dict) -> str:
    """The name of the gauge BMZ's mode ends this play on (gauge.rs `result_gauge`)."""
    gauges = {g["type"]: g for g in bmz["gauges"]}
    if mode == "Continue":
        return start
    if mode == "HardToGroove":
        return "Normal" if start in ("Hard", "Hazard") and gauges[start]["value"] <= 0 else start
    if mode not in ("BestClear", "SelectToUnder"):
        raise ValueError(f"unknown gauge auto shift {mode}")
    rank = BMZ_RANKS.index(start)
    low = min(rank, BMZ_RANKS.index(bottom))
    allowed = BMZ_RANKS[low:] if mode == "BestClear" else BMZ_RANKS[low:rank + 1]
    # result_gauge falls back to the current gauge. The first judgement or mine triggers auto shift.
    current = BMZ_RANKS[low]
    if not bmz["judge_events"] and not bmz["mine_hits"]:
        current = "Hazard" if mode == "BestClear" else start
    return next((name for name in reversed(allowed) if gauges[name]["qualified"]), current)


def gas_limit_explains(lamp: int, o: dict, row: dict) -> bool:
    """A lower lamp is BMZ's mode: it is the best one of the allowed gauges by OpenLR2's final HP,
    and OpenLR2 ended on another gauge. Never for OpenLR2's FULL COMBO, which both programs rank
    above the gauge (CheckClear, score.rs `compute_clear_type_for_rule`)."""
    if o["clear"] == 5:
        return False
    allowed = gas_allowed_gauges(row["gas"], GAUGE_SETTINGS[row["gauge"]], row["bottom"])
    best = max((GAUGE_LAMP[g][0] for g in allowed if o["R"]["hp"][g] >= GAUGE_LAMP[g][1]), default=1)
    return lamp == best and o["R"]["gas"][2] not in allowed


def explain(item: str, bmz: dict, o: dict, row: dict) -> str | None:
    """The shape that explains a difference of `item` in this play, if its values fit."""
    result = bmz["submission"]["result"]
    lamp = LAMPS.get(bmz["sent_clear"], -1)
    if item == "fast_slow_zero_offset":
        return "zero_offset_is_fast_in_bmz"
    rest = o["note_current"] - o["totalnotes"]
    if item == "min_bp" and rest > 0 and result["min_bp"] == o["minbp"] + rest:
        return "d4_more_processed_than_total"
    if item == "gas_lamp" and gas_limit_explains(lamp, o, row):
        return "gas_mode_limits_the_gauge"
    return None


def compare_values(bmz: dict, o: dict, gas: bool, proven: bool) -> list[list]:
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
        # A play OpenLR2 records, BMZ records too.
        ("recorded", bmz.get("recorded", True), True),
    ]
    if not gas:
        items.append(("clear", LAMPS.get(bmz["sent_clear"], -1), o["clear"]))
        items.append(("gauge", bmz["submission"]["rule"]["gauge"], BMZ_GAUGE_OF[o["R"]["gas"][0]]))
    diffs = [list(item) for item in items if item[1] != item[2]]
    for item in diffs:
        if item[0] == "fast_slow" and proven:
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
    # judge_case checks g_battle itself.
    for key in ("random_seed", "seed", "g_battle"):
        options.pop(key, None)
    kaleid = options.get("kaleid", {})
    kaleid.get("options", {}).pop("session_mode", None)
    return out


def check_single_2p(bmz: dict, arrange: str, arrange_2p: str) -> tuple | None:
    """E: a single play with a 2P option is sent with "normal", and is refused only where the 2P
    RANDOM table is drawn before a 1P S-RANDOM. (item, BMZ's value, the expected one)."""
    refused = arrange == "SRandom" and arrange_2p == "Random"
    expected = "LR2 rule single play with a 2P option is not sent" if refused else None
    if bmz.get("refusal") != expected:
        return "refusal", bmz.get("refusal"), expected
    sent = bmz["submission"].get("play_options", {}).get("arrange_2p")
    if not refused and sent != "normal":
        return "sent_arrange_2p", sent, "normal"
    return None


def judge_case(args, row: dict, request: dict | None, bmz: dict | None) -> dict:
    keys = ("id", "set", "label", "total_kind", "gauge", "gas", "bottom", "battle_arrange", "replication")
    result = {k: row[k] for k in keys if row.get(k)}

    def done(status: str, reason: str) -> dict:
        return result | {"status": status, "reason": reason}

    if row.get("excluded"):
        return done("excluded" if row["excluded"] in UNPLAYABLE else "error", row["excluded"])
    if request is None:
        return done("error", "no request")
    if bmz is None:
        return done("error", "bmz: no output")
    if "error" in bmz:
        return done("excluded" if bmz["error"] == BMZ_UNPLAYABLE else "error", f"bmz: {bmz['error']}")
    name = row["set"]
    chart = hashlib.sha256(Path(request["chart"]).read_bytes()).hexdigest()
    plays = [bmz, bmz["solo"]] if name == "D" and "solo" in bmz else [bmz]
    if any(play["submission"]["chart"].get("sha256") != chart for play in plays):
        return done("error", "bmz: played another chart (sha256)")
    gas = name.startswith("C")
    arrange, arrange_2p, seed = row["arrange"], row["arrange_2p"], int(row["lr2_seed"])
    mirrored = False
    if name == "D":
        if "solo" not in bmz:
            return done("error", "bmz: no solo play")
        flags = [play["submission"].get("play_options", {}).get("g_battle") for play in (bmz, bmz["solo"])]
        if flags != [True, False]:
            return done("diff", "wrong g_battle") | {"diffs": [["g_battle", flags, [True, False]]]}
        result["same_as_solo"] = without_session(bmz) == without_session(bmz["solo"])
        if not result["same_as_solo"]:
            return done("diff", "differs without the opponent") | {"diffs": [["same_as_solo", False, True]]}
        # What was applied to the own side is what OpenLR2 is given.
        arrange, arrange_2p = bmz["arrange"], "Normal"
        seed = bmz["lr2_seed"] if bmz["lr2_seed"] is not None else seed
        # RIVALCHART MIRROR of a RANDOM is BMZ's own option: it mirrors the lanes OpenLR2
        # places. OpenLR2 gets the placement as it is and the presses mirrored back.
        # NORMAL and MIRROR are sent as each other, which OpenLR2 can place by itself.
        if row.get("replication") == "RIVALCHART MIRROR" and arrange == "Random":
            mirrored = True
            edges = sorted(mirrored_edges(request["edges"], int(row["keymode"])), key=lambda e: (e[0], e[2]))
            request = request | {"edges": edges}
        if arrange not in ARRANGE_NAMES or (arrange == "SRandom" and bmz["s_random_scheme"] != "openlr2_v1"):
            return done("excluded", "bmz_own_arrangement")
    broken = check_export(bmz)
    if broken:
        return done("error", f"bmz export: {broken}")
    if bmz.get("lr2_undefined"):
        # OpenLR2 reads past a lane buffer in this play, as in fuzz.py: its result changes from run
        # to run, and it may crash.
        return done("excluded", "oracle_undefined")
    events = bmz["judge_events"]
    if mirrored:
        lanes = mirrored_edges([(0, lane, 0) for _, lane, _, _ in events], int(row["keymode"]))
        events = [[ms, moved[1], judge, offset] for (ms, _, judge, offset), moved in zip(events, lanes)]
    if gas and row.get("oracle_gauges"):
        gauges = [int(x) for x in row["oracle_gauges"].split()]
    elif row["gauge"] == "AutoShift":
        gauges = [2, 1]
    else:
        gauges = [GAUGE_SETTINGS[row["gauge"]]]
    modes = [False, True] if name == "D" else [False]
    if name == "E" and bmz.get("recorded", True):
        broken = check_single_2p(bmz, arrange, arrange_2p)
        if broken:
            return done("diff", broken[0]) | {"diffs": [list(broken)]}
    # A play BMZ does not send is not compared. An unrecorded one is still checked against OpenLR2.
    if bmz.get("refusal") and bmz.get("recorded", True):
        return done("excluded", f"refused: {bmz['refusal']}")
    diffs, shapes, o, unexplained = [], set(), None, False
    # A condition under which OpenLR2 records nothing has no values to compare. The others are
    # still compared, so that neither order of the conditions hides a difference.
    stray = None
    for gauge in gauges:
        for ghostbattle in modes:
            try:
                play = oracle_play(args, row, request, arrange, arrange_2p, seed, gauge, gas, ghostbattle)
            except OracleHang:
                return done("error", "oracle_hang")
            except RuntimeError as error:
                return done("error", f"oracle: {error}")
            # Without a processed note or a GOOD or better BMZ keeps no record, so there are
            # no submitted values to compare.
            if play["note_current"] == 0 or play["pg"] + play["gr"] + play["gd"] == 0:
                if bmz.get("recorded") is not False:
                    stray = ["recorded", bmz.get("recorded"), False]
                continue
            o = o or play
            mismatch = compare_events(events, play)
            unbacked = unbacked_zero_events(events, play, polled_edges(request["edges"]))
            items = compare_values(bmz, play, gas, mismatch is None and unbacked is None)
            if mismatch:
                items.append(["events", *mismatch])
            if unbacked:
                items.append(["zero_offset_without_note", *unbacked])
            if gas:
                lamp = LAMPS.get(bmz["sent_clear"], -1)
                relation = "equal" if lamp == play["clear"] else "lower" if lamp < play["clear"] else "higher"
                result.setdefault("lamps", []).append(relation)
                if relation == "lower" and name not in ("C1", "C2"):
                    items.append(["gas_lamp", lamp, play["clear"]])
                elif relation != "equal":
                    items.append(["clear", lamp, play["clear"]])
            for item in items:
                shape = explain(item[0], bmz, play, row)
                if shape:
                    shapes.add(shape)
                else:
                    unexplained = True
                if item not in diffs:
                    diffs.append(item)
    if o is None:
        # OpenLR2 recorded nothing under any condition.
        if stray:
            return done("diff", "recorded without a GOOD or better") | {"diffs": [stray]}
        return done("unrecorded", "")
    if stray:
        diffs.append(stray)
        unexplained = True
    if gas:
        chosen = o["R"]["gas"][2]
        border = 80.0 if chosen in (0, 3) else 2.0
        result["openlr2_gauge"] = GAUGE_NAMES[chosen] if o["R"]["hp"][chosen] >= border else "none"
        result["bmz_gauge"] = bmz["submission"]["rule"]["gauge"]
        qualified = {g["type"]: g["qualified"] for g in bmz["gauges"]}
        extra = []
        if qualified.get("ExHard") and not qualified.get("Hard"):
            extra.append(["exhard_without_hard", True, False])
        # Check BMZ's conversion independently of the gauge OpenLR2 could select.
        if bmz["submission"]["result"]["clear"] == "LightAssistEasy" and bmz["sent_clear"] != "Failed":
            extra.append(["assist_easy_but_not_failed", bmz["sent_clear"], "Failed"])
        # The AutoShift gauge setting (C1) is BestClear from Hazard down to AssistEasy.
        setting = (("BestClear", "Hazard", "AssistEasy") if row["gauge"] == "AutoShift"
                   else (row["gas"], row["gauge"], row["bottom"]))
        expected = gas_result_gauge(*setting, bmz)
        if result["bmz_gauge"] != expected:
            extra.append(["gauge", result["bmz_gauge"], expected])
        if extra:
            diffs += extra
            unexplained = True
    status, reason = "equal", ""
    if unexplained:
        status = "diff"
    elif diffs:
        status, reason = "known", " ".join(name for name in KNOWN if name in shapes)
    result.update(status=status, reason=reason, diffs=diffs, category=category(row, o), mine=mine_state(row, o),
                  events=len(events), zero_offset_events=sum(1 for e in events if e[3] == 0),
                  openlr2_total=o["H"].get("total_from_groove"),
                  chart_total=bmz["submission"]["chart"].get("total"))
    return result


def judge_load(args, row: dict, request: dict | None, dump: dict | None) -> dict:
    """B1: what both programs load, as loader_vs_oracle.py compares it."""
    result = {k: row[k] for k in ("id", "set", "label", "total_kind", "total_lines") if row.get(k)}

    def done(status: str, reason: str) -> dict:
        return result | {"status": status, "reason": reason}

    if row.get("excluded"):
        return done("excluded" if row["excluded"] in UNPLAYABLE else "error", row["excluded"])
    if request is None:
        return done("error", "no request")
    text = f"chart {request['chart']}\nkeymode {row['keymode']}\nseed 1\ngauge 0\nobjects 1\nlr2ir 1\nend 0\n"
    try:
        o = oracle_view(run_oracle(Path(args.oracle).resolve(), text, args.hang_timeout))
        if dump is None or dump["status"].get("status") != "dumped":
            return done("error", f"bmz: {dump['status'] if dump else 'no output'}")
        diffs = compare(o, bmz_view(dump["path"]))
    except Exception as error:  # noqa: BLE001
        return done("error", f"{type(error).__name__}: {error}")
    return done("diff" if diffs else "equal", "") | {"diffs": diffs,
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
            results = list(pool.map(
                lambda row: judge_load(args, row, requests.get(row["id"]), dumps.get(row["id"])), rows))
    else:
        if not args.bmz:
            raise SystemExit("--bmz is required")
        path = Path(args.bmz)
        exports = by_id(path, read_jsonl(path), {row["id"] for row in rows})

        def judge(row: dict) -> dict:
            try:
                return judge_case(args, row, requests.get(row["id"]), exports.get(row["id"]))
            except Exception as error:  # noqa: BLE001
                return {k: row[k] for k in ("id", "set", "label", "gauge") if row.get(k)} | {
                    "status": "error", "reason": f"{type(error).__name__}: {error}"}

        with ThreadPoolExecutor(args.jobs) as pool:
            results = list(pool.map(judge, rows))
    (folder / "results.jsonl").write_text("".join(json.dumps(r) + "\n" for r in results), encoding="utf-8")
    return results


STATUSES = ("equal", "known", "unrecorded", "diff", "error", "excluded")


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


def report(results: list[dict]) -> bool:
    """Prints the report; whether no case is `diff` or `error`."""
    by_set: dict = {}
    for r in results:
        by_set.setdefault(r["set"], []).append(r)
    for name, items in by_set.items():
        print(f"\n# Set {name}: {len(items)} cases")
        print(json.dumps(Counter(r["status"] for r in items)))
        refused = sum(str(r.get("reason", "")).startswith("refused: ") for r in items)
        if refused:
            print(f"not compared because BMZ does not send them: {refused}")
        reasons = Counter(f"{r['status']}: {r.get('reason')}" for r in items if r.get("reason"))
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
            table("opponent x CHART REPLICATION", items,
                  lambda r: f"{r.get('battle_arrange')} x {r.get('replication')}",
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
            names = Counter(str(d[0] if isinstance(d, list) else d.split()[0]) for r in differing for d in r["diffs"])
            print(f"\ndiffering items: {json.dumps(names)}")
            for r in differing[:20]:
                print(f"  {r['id']} {r.get('label', '')} {r.get('reason', '')} {r['diffs'][:4]}")
        errors = [r for r in items if r["status"] == "error"]
        if errors:
            print("\nerrors:")
            for r in errors[:20]:
                print(f"  {r['id']} {r.get('label', '')} {r.get('reason', '')}")
    return not any(r["status"] in ("diff", "error") for r in results)


def read_results(folders: list) -> list[dict]:
    """The results of the shards, which must be one for every case of their manifests."""
    results: list[dict] = []
    seen: set = set()
    for folder in map(Path, folders):
        rows, _ = read_shard(folder)
        path = folder / "results.jsonl"
        found = by_id(path, read_jsonl(path), {row["id"] for row in rows})
        missing = [row["id"] for row in rows if row["id"] not in found]
        if missing:
            raise SystemExit(f"{path}: no result for {len(missing)} of {len(rows)} cases, first {missing[0]}")
        for case_id, item in found.items():
            if item.get("status") not in STATUSES:
                raise SystemExit(f"{path}: id {case_id} has no known status: {item.get('status')!r}")
            if case_id in seen:
                raise SystemExit(f"{path}: duplicate id {case_id} across the folders")
            seen.add(case_id)
            results.append(item)
    return results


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
        results = run(args)
    else:
        results = read_results(args.folders)
    return 0 if report(results) else 1


if __name__ == "__main__":
    raise SystemExit(main())
