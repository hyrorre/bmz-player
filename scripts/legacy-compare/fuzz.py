"""Differential fuzz test: OpenLR2 (oracle) vs BMZ LR2 on synthetic input.

Each case is a random BMS chart and a random play on it. The chart mixes the
constructs the LR2 loader treats specially (BPM / extended BPM / STOP changes,
measure lengths, large divisions, LN channels, #LNOBJ, mines, invisible notes,
overlapping objects, #RANDOM, objects at position 0, odd characters). The play
mixes accurate, early, late and missing presses, LN holds and early releases,
mine hits and stray presses, with a random arrangement and gauge.

Per case:
1. load: the oracle (`end 0`) and the BMZ runner (`dump_path`) load the chart
   with the NORMAL arrangement; compared as in loader_vs_oracle.py.
1b. arranged load: S-RANDOM, DP FLIP and every --dp-matrix case are loaded again
   (per side NORMAL / MIRROR / RANDOM / S-RANDOM, scratch randomisation `randSC`), compared lane by
   lane in order with exact times. A chart OpenLR2 never finishes placing (the oracle gives no
   result within `--hang-timeout`) must be reported by the runner as `would_not_terminate`, and the
   other way round (`wont_terminate`); any other pairing is `s_random_differs`.
2. play: the key edges are written as an .lr2rep (options in its header) and
   replayed through the oracle and the runner (`oracle_output_path`); compared
   as in oracle_vs_bmz.py with tolerance 0.
Failing cases keep their chart, replay and both outputs in the output folder.

With `--parity <set>` nothing is compared: one shard of the cases of the LR2 IR submission
comparison is written (charts, `cases.jsonl` for BMZ's export test, `manifest.csv` with the
conditions of every case). `submission_vs_oracle.py` compares them. The sets are in the README.

With `--course`, every play is a stage of a grade or other course: half start
with random carried HP, and after that each pair is chained, so that the second
chart starts from the HP the oracle left after the first one (`play_differs`
covers both).
"""

import argparse
import csv
import hashlib
import itertools
import json
import math
import random
import re
import shutil
import struct
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from loader_vs_oracle import OracleHang as LoaderOracleHang  # noqa: E402
from loader_vs_oracle import bmz_view, compare_order, oracle_view  # noqa: E402
from loader_vs_oracle import run_oracle as loader_oracle  # noqa: E402
from loader_vs_oracle import compare as compare_load  # noqa: E402
from oracle_vs_bmz import compare as compare_play  # noqa: E402
from oracle_vs_bmz import parse  # noqa: E402
from replay_to_oracle import oracle_input  # noqa: E402

B36 = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"
# Visible note channels (second digit) per side for each key mode.
KEYS = {5: "123456", 7: "12345689", 9: "123456789", 10: "123456", 14: "12345689"}
DIVISIONS = [1, 2, 3, 4, 6, 8, 12, 16, 24, 32, 48, 64, 96, 192, 7, 9, 13, 384, 1000]


def b36(n: int) -> str:
    return B36[n // 36] + B36[n % 36]


def data(rng: random.Random, division: int, density: float, value) -> str:
    return "".join(value() if rng.random() < density else "00" for _ in range(division))


def standard_pms_channel(line: str) -> str:
    # BME keys 6/7/8/9 use x8/x9/x6/x7. Convert taps, hidden notes, LNs and mines alike.
    if len(line) >= 7 and line[6] == ":" and line[4] in "135D" and line[5] in "6789":
        return line[:4] + "246E"["135D".index(line[4])] + "4523"["6789".index(line[5])] + line[6:]
    return line


def gen_chart(rng: random.Random, keymode: int) -> str:
    sides = 2 if keymode >= 10 else 1
    lines = [f"#PLAYER {3 if sides == 2 else 1}", "#TITLE fuzz", "#ARTIST fuzz"]
    if rng.random() < 0.98:
        lines.append(f"#BPM {rng.choice([60, 120, 150, 155.5, 180, 222, 300, 999, 33.3])}")
    if rng.random() < 0.9:
        lines.append(f"#RANK {rng.choice([0, 1, 2, 3, 3, 4, -1])}")
    if rng.random() < 0.5:
        lines.append(f"#TOTAL {rng.choice([100, 160, 200, 300.5, 1000, 0, 20])}")
    if rng.random() < 0.3:
        lines.append(f"#DEFEXRANK {rng.choice([50, 100, 120])}")
    lnobj = None
    if rng.random() < 0.3:
        lnobj = rng.choice(["ZZ", "0Z", "1A"])
        lines.append(f"#LNOBJ {lnobj}")
    if rng.random() < 0.5:
        lines.append("#LNTYPE 1")
    wavs = [b36(i) for i in range(1, 30)]
    for w in wavs:
        lines.append(f"#WAV{w} s{w}.wav")
    bpm_ids = [b36(i) for i in range(1, 6)]
    for b in bpm_ids:
        lines.append(f"#BPM{b} {rng.choice([90, 140.25, 200, 400, 75, 0.5, -120] * 4 + [0])}")
    stop_ids = [b36(i) for i in range(1, 6)]
    for s in stop_ids:
        lines.append(f"#STOP{s} {rng.choice([48, 96, 192, 1, 500, -48, 0])}")

    def wav() -> str:
        return rng.choice(wavs)

    measures = rng.randint(3, 12)
    body: list[str] = []
    for m in range(measures):
        def add(ch: str, division: int, density: float, value) -> None:
            body.append(f"#{m:03d}{ch}:{data(rng, division, density, value)}")

        if rng.random() < 0.2:
            body.append(f"#{m:03d}02:{rng.choice(['0.5', '0.75', '1.5', '0.125', '2', '0.001', '1.0'])}")
        if rng.random() < 0.25:
            add("03", rng.choice([1, 2, 4, 8]), 0.5, lambda: f"{rng.randint(1, 255):02X}")
        if rng.random() < 0.2:
            add("08", rng.choice([1, 2, 4]), 0.5, lambda: rng.choice(bpm_ids))
        if rng.random() < 0.15:
            add("09", rng.choice([1, 2, 4, 8]), 0.4, lambda: rng.choice(stop_ids))
        if rng.random() < 0.5:
            add("01", rng.choice(DIVISIONS), 0.3, wav)
        if rng.random() < 0.1:
            add(rng.choice(["04", "07"]), 4, 0.5, wav)
        for side in range(sides):
            for key in KEYS[keymode]:
                ch = str(side + 1) + key
                has_note = rng.random() < 0.45
                if has_note:
                    division = rng.choice(DIVISIONS)
                    density = 0.25 if division <= 64 else 0.02
                    if lnobj and rng.random() < 0.2:
                        add(ch, division, density, lambda: lnobj if rng.random() < 0.4 else wav())
                    else:
                        add(ch, division, density, wav)
                if rng.random() < 0.12:  # LN channel
                    add(str(side + 5) + key, rng.choice([2, 4, 8, 16]), 0.3, wav)
                if rng.random() < 0.06:  # invisible
                    add(str(side + 3) + key, rng.choice([4, 8]), 0.3, wav)
                if rng.random() < (0.08 if has_note else 0.005):  # mine: value is the damage
                    add(("D" if side == 0 else "E") + key, rng.choice([4, 8, 16]), 0.3,
                        lambda: rng.choice(["01", "05", "0A", "ZZ", "1Z", "10"]))
    # Guarantee the channels that fix the key mode (LR2 takes it from song.db).
    marks = (["18"] if keymode in (7, 14) else []) + (["21"] if sides == 2 else [])
    for ch in marks:
        body.append(f"#{rng.randint(1, measures - 1):03d}{ch}:00{wav()}")
    if rng.random() < 0.3:  # an object exactly at the start shifts every position by 1 measure
        body.append(f"#000{rng.choice(['11', '16', '13'] + (['21'] if sides == 2 else []))}:{wav()}")
    if rng.random() < 0.2:
        # Lines whose objects are in a non-transitive order under LR2's comparator.
        n = rng.choice([9781, 9789, 4999, 20011])
        body.append(f"#{rng.randint(0, measures - 1):03d}01:" + wav() * n)
    if rng.random() < 0.15:
        body.append(f"#{rng.randint(0, measures - 1):03d}{rng.choice(['11', '12'])}:{wav()}0{wav()}")  # odd length
    if rng.random() < 0.15:
        body.append(f"#{rng.randint(0, measures - 1):03d}11:{wav()}!!{wav()}zz")  # invalid characters
    if rng.random() < 0.2:
        key = rng.choice(KEYS[keymode])
        body.append("#RANDOM 2")
        body.append("#IF 1")
        body.append(f"#{rng.randint(0, measures - 1):03d}1{key}:{wav()}00{wav()}00")
        body.append("#ENDIF")
        body.append("#IF 2")
        body.append(f"#{rng.randint(0, measures - 1):03d}1{key}:00{wav()}00{wav()}")
        body.append("#ENDIF")
        body.append("#ENDRANDOM")
    add_shapes(rng, body, lines, keymode, sides, measures, wavs)
    if keymode == 9:
        layout = rng.choice(("standard", "bme", "mixed"))
        if layout == "standard":
            body = [standard_pms_channel(line) for line in body]
        elif layout == "mixed":
            body = [standard_pms_channel(line) if rng.randrange(2) else line for line in body]
    rng.shuffle(body)
    if rng.random() < 0.1:
        body = [b.lower() if rng.random() < 0.3 else b for b in body]
    return "\r\n".join(lines + body) + "\r\n"


def add_shapes(rng: random.Random, body: list[str], header: list[str], keymode: int, sides: int,
               measures: int, wavs: list[str]) -> None:
    """Objects that put many notes at one time or very close together, which S-RANDOM's redraws and
    its held-lane and recent-note tests have to handle."""
    keys = KEYS[keymode]

    def lane(side: int, key: str) -> str:
        return str(side + 1) + key

    if rng.random() < 0.4:  # the same position on several lanes (chords)
        m, division = rng.randrange(measures), rng.choice([4, 8, 16, 48])
        pattern = data(rng, division, 0.4, lambda: rng.choice(wavs))
        for side in range(sides):
            for key in rng.sample(keys, rng.randint(2, len(keys))):
                body.append(f"#{m:03d}{lane(side, key)}:{pattern}")
    if rng.random() < 0.3:  # a normal note and an LN object of one key at one position
        m, key = rng.randrange(measures), rng.choice(keys)
        side = rng.randrange(sides)
        body.append(f"#{m:03d}{lane(side, key)}:{wavs[0]}00{wavs[1]}00")
        body.append(f"#{m:03d}{side + 5}{key}:{wavs[0]}{wavs[2]}00{wavs[3]}")
    if rng.random() < 0.3:  # notes inside a long note
        m, key = rng.randrange(measures), rng.choice(keys)
        side = rng.randrange(sides)
        body.append(f"#{m:03d}{side + 5}{key}:{wavs[0]}0000000{wavs[1]}")
        other = rng.choice(keys)
        body.append(f"#{m:03d}{lane(side, other)}:00{wavs[2]}00{wavs[3]}00{wavs[4]}00")
        body.append(f"#{m:03d}{lane(side, key)}:0000{wavs[5]}000000")
    if rng.random() < 0.15:  # spacing under 1 ms
        header.append("#BPM 999")
        m, key = rng.randrange(measures), rng.choice(keys)
        for side in range(sides):
            body.append(f"#{m:03d}{lane(side, key)}:" + data(rng, 1000, 0.05, lambda: rng.choice(wavs)))
    if rng.random() < 0.3 and keymode in (7, 14):  # the scratch with a key at one time
        m = rng.randrange(measures)
        pattern = data(rng, rng.choice([4, 8]), 0.5, lambda: rng.choice(wavs))
        for side in range(sides):
            body.append(f"#{m:03d}{lane(side, '6')}:{pattern}")
            body.append(f"#{m:03d}{lane(side, '1')}:{pattern}")


def lr2_scan_keymode(data: bytes, pms: bool = False) -> int:
    """LR2's song.db key mode (ParseBMSMETA in LR2_songmanage.cpp), ported separately
    from BMZ so the two can be compared."""
    if pms:
        return 9
    mode, skip = 5, False
    for raw in data.split(b"\n"):
        for line in (raw[i:i + 102399] for i in range(0, max(len(raw), 1), 102399)):
            if line.startswith(b"#IF") and not line.startswith(b"#IF 1"):
                skip = True
            elif line.startswith(b"#ENDIF"):
                skip = False
            elif line[:1] != b"#" or skip:
                pass
            elif line.startswith(b"#FP/DSC"):
                return 9
            elif len(line) > 5 and all(48 <= c <= 57 for c in line[1:6]):
                ch = (line[4] - 48) * 10 + line[5] - 48
                if 51 <= ch <= 69:
                    ch -= 40
                if 31 <= ch <= 49:
                    ch -= 20
                if ch in (18, 19, 38, 39, 58, 59):
                    mode = {5: 7, 10: 14}.get(mode, mode)
                elif ch in (28, 29, 48, 49, 68, 69):
                    mode = 14
                elif 20 < ch <= 29 or 40 < ch <= 49 or 61 <= ch <= 69:
                    mode = {5: 10, 7: 14}.get(mode, mode)
    return mode


def gentle_chart(rng: random.Random, text: str) -> str:
    """A chart that HARD can finish: usually without mines and with a high TOTAL."""
    lines = text.split("\r\n")
    if rng.random() < 0.7:
        lines = [x for x in lines if not re.match(r"#\d{3}[DE]\d:", x, re.IGNORECASE)]
    if rng.random() < 0.7:
        lines = [x for x in lines if not x.upper().startswith("#TOTAL")]
        lines.insert(1, f"#TOTAL {rng.choice([300, 600, 1000])}")
    return "\r\n".join(lines)


def completed_counts(stages) -> dict:
    names = ("GROOVE", "HARD", "HAZARD", "EASY")
    counts: dict = {}
    for c in stages:
        if c.get("status") == "equal" and c.get("closed") is False:
            key = f"{c['course']} {names[c['gauge']]}"
            counts[key] = counts.get(key, 0) + 1
    return dict(sorted(counts.items()))


def gen_edges(rng: random.Random, notes: list[tuple], lanes: list[int],
              clean: bool = False) -> list[tuple[int, int, int]]:
    """notes: (lane, realTiming, realTiming_ln, mine) from the oracle.
    `clean` plays well, so that the play finishes: nearly every note is hit
    close to its time, with no mine presses and hardly any stray press."""
    style = rng.random()  # overall accuracy of this play
    miss = rng.choice([0.0, 0.0, 0.02, 0.1])
    spread = rng.choice([3, 10, 25])
    spans: dict[int, list[tuple[int, int]]] = {}
    for lane, rt, ln, mine in notes:
        if lane not in lanes:
            continue  # a key the key mode has no input for (e.g. 6/7 in a 10-key chart)
        if mine > 0:
            if not clean and rng.random() < 0.3:
                start = max(int(rt) + rng.randint(-30, 30), 0)
                spans.setdefault(lane, []).append((start, start + rng.randint(1, 120)))
            continue
        if clean:
            if rng.random() < miss:
                continue
            start = max(int(rt) + round(rng.gauss(0, spread)), 0)
            end = int(ln) + round(rng.gauss(0, spread)) if ln > rt else start + rng.randint(1, 20)
            spans.setdefault(lane, []).append((start, max(end, start + 1)))
            continue
        r = rng.random()
        if r < 0.1 * (1 + style):
            continue  # miss
        if r < 0.75:
            offset = round(rng.gauss(0, 8 + 40 * style))
        else:
            offset = rng.randint(-400, 400)
        start = int(rt) + offset
        if ln > rt:
            end = int(ln) + (round(rng.gauss(0, 20)) if rng.random() < 0.8 else -rng.randint(0, int(ln - rt) + 50))
        else:
            end = start + rng.randint(1, 150)
        start = max(start, 0)
        spans.setdefault(lane, []).append((start, max(end, start + 1)))
    last = int(max((max(rt, ln) for _, rt, ln, _ in notes), default=2000))
    for _ in range(rng.randint(0, 2 if clean else 40)):  # stray presses
        start = rng.randint(0, last + 500)
        spans.setdefault(rng.choice(lanes), []).append((start, start + rng.randint(1, 300)))
    edges = []
    for lane, items in spans.items():
        items.sort()
        merged: list[list[int]] = []
        for start, end in items:
            start = max(start, 0)
            if merged and start <= merged[-1][1]:
                # Same-poll release and press is allowed and exercised.
                if start == merged[-1][1] and rng.random() < 0.5:
                    merged.append([start, end])
                else:
                    merged[-1][1] = max(merged[-1][1], end)
            else:
                merged.append([start, end])
        for start, end in merged:
            edges.append((start, lane, 1))
            edges.append((end, lane, 0))
    edges.sort(key=lambda e: (e[0], e[2]))  # release before press at the same ms
    return edges


def replay_bytes(edges, arrange: int, seed: int, gauge: int, fixed: int,
                 arrange_2p: int | None = None, randsc: int = 0, randsc_2p: int = 0,
                 dpflip: int = 0) -> bytes:
    rows = [(0, op, 0) for op in (107, 201, 202, 204, 205, 90, 157)]
    rows += [(0, 103, arrange), (0, 153, arrange if arrange_2p is None else arrange_2p),
             (0, 106, randsc), (0, 156, randsc_2p), (0, 105, fixed), (0, 155, fixed),
             (0, 206, dpflip), (0, 200, seed), (0, 101, gauge)]
    for ms, lane, press in edges:
        rows.append((ms, lane if lane < 10 else lane + 10, press))
    return b"".join(struct.pack("<iB3xi", *r) for r in rows)


def finite(text: str) -> bool:
    """MSVC prints NaN as `-nan(ind)`."""
    try:
        return math.isfinite(float(text))
    except ValueError:
        return False


class OracleHang(RuntimeError):
    """The oracle gave no result in time: OpenLR2 never finishes its S-RANDOM loop."""


def run_oracle(oracle: Path, text: str, hang_timeout: float | None = None) -> list[str]:
    try:
        proc = subprocess.run([str(oracle)], input=text.encode("utf-8"), capture_output=True,
                              cwd=oracle.parent, timeout=hang_timeout or 600)
    except subprocess.TimeoutExpired as error:
        if hang_timeout:
            raise OracleHang(f"no result in {hang_timeout} s") from error
        raise
    if proc.returncode != 0:
        raise RuntimeError(f"oracle exit {proc.returncode:#x}: {proc.stderr.decode('utf-8', 'replace')[:200]}")
    return proc.stdout.decode("utf-8", "replace").splitlines()


def run_runner(runner: str, requests: list[dict]) -> list[dict]:
    if not requests:
        return []
    proc = subprocess.run([runner], input=("\n".join(json.dumps(r) for r in requests) + "\n").encode("utf-8"),
                          capture_output=True, timeout=36000)
    results = [json.loads(x) for x in proc.stdout.decode("utf-8", "replace").splitlines()]
    if proc.returncode or len(results) != len(requests):
        raise RuntimeError(f"runner exit {proc.returncode}, {len(results)}/{len(requests)} responses: "
                           f"{proc.stderr.decode('utf-8', 'replace')[:200]}")
    return results


def random_course_hp(rng: random.Random, selected: int) -> list[float]:
    """Carried HP, mostly near the 0.6 threshold (32) and the closing HP (2).
    The selected gauge is alive, as the course would have ended otherwise."""
    near = [0.0, 1.9999999999999998, 2.0, 2.5, 3.2, 4.0, 30.0, 31.9, 32.0, 33.0, 80.0, 99.95, 100.0]
    hp = [rng.choice(near) if rng.random() < 0.7 else rng.uniform(0.0, 100.0) for _ in range(6)]
    hp[selected] = max(hp[selected], rng.choice([2.0, 2.04, 3.0, 31.9, 32.0]))
    return hp


def course_request(c: dict) -> dict:
    request = {"course": c["course"]} if "course" in c else {}
    if "start_hp" in c:
        # Strings, so that the runner reads each double exactly.
        request["start_hp"] = [repr(hp) for hp in c["start_hp"]]
    return request


def course_lines(c: dict) -> str:
    if "course" not in c:
        return ""
    lines = f"course {2 if c['course'] == 'grade' else 0}\n"
    if "start_hp" in c:
        lines += "hp " + " ".join(map(repr, c["start_hp"])) + "\n"
    return lines


def dp_matrix(seeds: list[int]):
    """One hundred DP configurations per LR2 seed, including both scratch options."""
    options = [(0, 0), (1, 0), (2, 0), (3, 0), (3, 1)]
    for seed, mode, flip, (p1, sc1), (p2, sc2) in itertools.product(
            seeds, (10, 14), (0, 1), options, options):
        yield {"lr2_seed": seed, "keymode": mode, "dpflip": flip,
               "arrange": p1, "arrange_2p": p2, "randsc": sc1, "randsc_2p": sc2,
               "s_random": 3 in (p1, p2)}


# The LR2 IR submission comparison (`--parity`).

# `#TOTAL` writings: (kind, lines). `None` leaves the line out.
TOTAL_KINDS = {
    "absent": [[]],
    "below_one": [["#TOTAL 0"], ["#TOTAL -50"]],
    "fraction_below_one": [["#TOTAL 0.5"], ["#TOTAL .5"], ["#TOTAL 0.99"]],
    "fraction": [["#TOTAL 160.9"], ["#TOTAL 300.5"], ["#TOTAL 95.9"], ["#TOTAL 96.1"]],
    "small": [[f"#TOTAL {n}"] for n in (1, 20, 79, 80, 81, 95, 96, 97)],
    "large": [[f"#TOTAL {n}"] for n in (100, 160, 1000, 99999999999)],
    "invalid": [[f"#TOTAL {v}"] for v in ("abc", "", "1e3", "0x10", "+200", "200abc")],
    "separator": [["#total 200"], ["#TOTAL  200"], [" #TOTAL 200"], ["#TOTAL\t200"], ["#TOTAL\u3000200"]],
    "lines": [["#TOTAL 100", "#TOTAL 300"], ["#TOTAL 300", "#TOTAL abc"],
              ["#RANDOM 2", "#IF 1", "#TOTAL 100", "#ENDIF", "#IF 2", "#TOTAL 300", "#ENDIF", "#ENDRANDOM"]],
}
B1_NOTES = (1, 2, 399, 400, 401, 599, 600, 601, 2000)
# BMZ's gauge setting -> OPTION_GAUGE_*.
GAUGE_SETTINGS = {"Normal": 0, "Hard": 1, "Hazard": 2, "Easy": 3}
ARRANGE_NAMES = ("Normal", "Mirror", "Random", "SRandom")
REPLICATIONS = ("RIVALCHART", "RIVALCHART MIRROR", "RIVALOPTION", "NONE")
PARITY_ATTEMPTS = 8
PARITY_SETS = ("A", "B1", "B2", "C1", "C2", "C3", "C4", "C5", "C6", "D", "E", "hand")
B2_KINDS = tuple(TOTAL_KINDS)
MANIFEST = ("id", "set", "label", "keymode", "total_kind", "total_lines", "end_kind", "stop_ms", "exit_ms",
            "mine_chart", "gauge", "gas", "bottom", "arrange", "arrange_2p", "lr2_seed", "oracle_gauges",
            "battle_arrange", "replication", "mine_only_lanes", "excluded")


def is_mine_line(line: str) -> bool:
    return len(line) > 6 and line[0] == "#" and line[1:4].isdigit() and line[4].upper() in "DE" and line[6] == ":"


def set_mines(text: str, wanted: bool) -> str:
    lines = text.split("\r\n")
    if not wanted:
        return "\r\n".join(x for x in lines if not is_mine_line(x))
    if not any(map(is_mine_line, lines)):
        # A mine on a lane that has a note, so that the lane is not one of mines only.
        note = next((x for x in lines if len(x) > 6 and x[0] == "#" and x[4] == "1" and x[6] == ":"), None)
        if note:
            lines.insert(-1, f"#{note[1:4]}D{note[5]}:00ZZ")
    return "\r\n".join(lines)


def set_total(text: str, total: list[str]) -> str:
    lines = [x for x in text.split("\r\n") if not x.upper().startswith("#TOTAL")]
    return "\r\n".join(lines[:1] + total + lines[1:])


def counted_chart(notes: int) -> str:
    """A 7-key chart (5-key when it has few notes) of exactly `notes` notes."""
    lines = ["#PLAYER 1", "#TITLE total", "#BPM 150", "#RANK 2", "#WAV01 a.wav"]
    channels = ["11", "12", "13", "14", "15", "18", "19"]
    measure, left = 1, notes
    while left > 0:
        for channel in channels:
            take = min(left, 8)
            if take:
                lines.append(f"#{measure:03d}{channel}:" + "01" * take + "00" * (8 - take))
                left -= take
        measure += 1
    return "\r\n".join(lines) + "\r\n"


def oracle_text(path: str, keymode: int, arrange: str, arrange_2p: str, seed: int, gauge: int) -> str:
    return (f"chart {path}\nkeymode {keymode}\nrandom {ARRANGE_NAMES.index(arrange)} "
            f"{ARRANGE_NAMES.index(arrange_2p)}\nseed {seed}\ngauge {gauge}\n")


def arranged_notes(args, path: str, keymode: int, arrange: str, arrange_2p: str, seed: int):
    """The notes where OpenLR2 puts them, or the reason the chart cannot be played."""
    text = oracle_text(path, keymode, arrange, arrange_2p, seed, 0) + "end 0\n"
    try:
        lines = run_oracle(Path(args.oracle).resolve(), text, args.hang_timeout)
    except OracleHang:
        return None, "oracle_hang"
    except Exception as error:  # noqa: BLE001
        return None, f"oracle_error: {error}"
    fields = [x.split(",") for x in lines if x.startswith("N,")]
    if not all(finite(v) for f in fields for v in f[3:5]):
        return None, "oracle_unplayable"
    notes = [(int(f[1]), float(f[3]), float(f[4]), int(f[5])) for f in fields]
    if not any(mine <= 0 for _, _, _, mine in notes):
        return None, "no_notes"
    if max(max(rt, ln) for _, rt, ln, _ in notes) > 600_000:
        return None, "over_600_s"
    return notes, None


def playable_lanes(keymode: int) -> list[int]:
    keys = 7 if keymode in (7, 14) else 5
    return list(range(0, keys + 1)) + (list(range(10, 11 + keys)) if keymode >= 10 else [])


def mirrored_edges(edges, keymode: int):
    keys = 7 if keymode in (7, 14) else 5
    return [(ms, keys + 1 - lane if 1 <= lane <= keys else lane, press) for ms, lane, press in edges]


def pick_end(rng: random.Random, notes, kinds) -> tuple[str, int | None, int | None]:
    """(kind, stop_ms, exit_ms) by the shares in `kinds`."""
    playable = [(rt, max(rt, ln)) for _, rt, ln, mine in notes if mine <= 0]
    first, last = int(min(rt for rt, _ in playable)), int(max(end for _, end in playable))
    value, total = rng.random(), 0.0
    for kind, share in kinds:
        total += share
        if value < total:
            break
    if kind == "stop":
        return kind, rng.randint(max(first, 1), max(last, first, 1)), None
    if kind == "early":
        return kind, rng.randint(1, max(first + 100, 1)), None
    if kind == "exit":
        return kind, None, max(int(max(max(rt, ln) for _, rt, ln, _ in notes)), 0) + rng.randint(1500, 2500)
    return kind, None, None


def shard_config(name: str, index: int, rng: random.Random) -> dict:
    """The conditions of case `index` of a set."""
    cfg = {"keymodes": [5, 7, 10, 14], "gauge": ("Normal", "Hard", "Hazard", "Easy")[index % 4], "gas": "Off",
           "bottom": "AssistEasy", "mine": (index // 4) % 2 == 0, "arranges": ("Normal", "Mirror", "Random"),
           "ends": (("full", 0.5), ("stop", 0.35), ("early", 0.05), ("exit", 0.1))}
    if name == "B2":
        cfg.update(ends=(("full", 1.0),), mine=None)
    elif name.startswith("C"):
        cfg.update(keymodes=[5, 7], arranges=("Normal", "Random"), ends=(("full", 0.9), ("stop", 0.1)),
                   mine=rng.random() < 0.5)
        start = ("Hazard", "Hard", "Normal", "Easy")[index % 4]
        if name == "C1":
            cfg.update(gauge="AutoShift", gas="Off", oracle_gauges=[2, 1])
        elif name in ("C2", "C3"):
            cfg.update(gauge=start, gas="BestClear" if name == "C2" else "SelectToUnder")
        elif name in ("C4", "C5"):
            cfg.update(gauge=start, gas="HardToGroove" if name == "C4" else "Continue")
        else:
            cfg.update(gauge=("Hard", "Normal")[index % 2], gas="BestClear",
                       bottom=("Easy", "Normal")[(index // 2) % 2])
    elif name == "D":
        cfg.update(keymodes=[5, 7], mine=None, ends=(("full", 0.8), ("stop", 0.2)))
    elif name == "E":
        cfg.update(keymodes=[(5, 7)[(index // 16) % 2]], mine=rng.random() < 0.5,
                   gauge=("Normal", "Hard", "Hazard", "Easy")[(index // 32) % 4])
    return cfg


def hand_cases() -> list[dict]:
    """Shapes the random cases rarely or never make. Times are ms at BPM 120 (measure = 2000 ms)."""
    def chart(total: int, body: list[str]) -> str:
        return "\r\n".join(["#PLAYER 1", "#BPM 120", "#RANK 2", f"#TOTAL {total}", "#WAV01 a.wav", *body]) + "\r\n"

    def press(lane: int, ms: int, length: int = 50):
        return [(ms, lane, 1), (ms + length, lane, 0)]

    cases = []

    def add(label: str, text: str, gauge: str, edges, stop_ms=None, end_kind=None):
        cases.append({"label": label, "text": text, "gauge": gauge, "stop_ms": stop_ms, "end_kind": end_kind,
                      "edges": sorted(edges, key=lambda e: (e[0], e[2]))})

    ten = ["#00111:01010101010101010101"]  # 10 notes, 200 ms apart, from 2000 ms
    for border, total in (("above", 200), ("below", 20)):
        for mix, late in (("pgreat", 0), ("great", 30), ("good", 70)):
            edges = [e for i in range(10) for e in press(1, 2000 + 200 * i + (late if i == 0 else 0))]
            add(f"full_combo_{mix}_{border}", chart(total, ten), "Normal", edges)
    # D-2: both notes are PGREAT, then a mine takes HARD to 0.
    two = ["#00111:01010000", "#00112:01000000"]
    notes = press(1, 2000) + press(1, 2500) + press(2, 2000)
    add("mine_after_last_note", chart(200, two + ["#002D2:ZZ000000"]), "Hard", notes + press(2, 4000))
    add("mine_at_last_note", chart(200, two + ["#001D2:00ZZ0000"]), "Hard", notes + press(2, 2500))
    # Empty POORs only: presses inside the window before a note far away.
    empty = [e for i in range(30) for e in press(1, 3000 + 25 * i, 10)]
    add("empty_poor_closes_hard", chart(200, ["#00211:01", "#00311:01"]), "Hard", empty)
    # D-4 (the chart of the test o14_1): the LN replaces a note it overlaps, two of one note processed.
    overlap = ["#00151:00010100", "#001D1:00020000", "#00112:01", "#00118:00"]
    add("more_processed_than_total", chart(200, overlap), "Normal", press(2, 2000, 100) + press(1, 2500, 500))
    add("one_note_no_input", chart(200, ["#00111:01"]), "Normal", [])
    add("bad_poor_then_stop", chart(200, ["#00111:01000100", "#00211:01"]), "Normal", press(1, 2150), 3500)
    # 1 ms late on every note: no press at offset 0.
    add("full_combo_1ms_late", chart(200, ten), "Normal",
        [e for i in range(10) for e in press(1, 2001 + 200 * i)])
    # An LN whose head is pressed at offset 0 and released early: the end takes the head's side.
    add("long_note_head_on_time_bad_end", chart(200, ["#00151:0101", "#00211:01"]), "Normal",
        press(1, 2001, 100) + press(1, 4001))
    add("long_note_head_on_time_early_release", chart(200, ["#00151:0101", "#00211:01"]), "Normal",
        press(1, 2000, 100) + press(1, 4001))
    # A mine hit in the middle of a play.
    add("mine_hit", chart(200, ["#00111:01010100", "#001D1:00000001"]), "Normal",
        press(1, 2001) + press(1, 2501) + press(1, 3001) + press(1, 3501))
    add("stop_with_notes_left", chart(200, ten), "Normal", press(1, 2001) + press(1, 2201), 2400)
    add("exit_after_all_notes", chart(200, ["#00111:01", "#00901:01"]), "Normal", press(1, 2001), 4000, "exit")
    return cases


def parity_case(args, out: Path, name: str, index: int) -> tuple[dict, dict | None]:
    """One case: the manifest row and the request for BMZ (`None` when the case is excluded).

    A chart that cannot be played (the reasons of `arranged_notes`) is replaced by another one, up
    to `PARITY_ATTEMPTS` times.
    """
    for attempt in range(PARITY_ATTEMPTS):
        row, request = parity_attempt(args, out, name, index, attempt)
        if request is not None:
            break
    return row, request


def parity_attempt(args, out: Path, name: str, index: int, attempt: int) -> tuple[dict, dict | None]:
    rng = random.Random(f"{name}:{args.seed}:{index}:{attempt}")
    cfg = shard_config(name, index, rng)
    keymode = rng.choice(cfg["keymodes"])
    text = gen_chart(rng, keymode)
    # With a negative BPM, Scene04_Play mirrors the judging clock and ends the play at
    # `song_runtime`; the oracle does neither, so these charts keep the speed but not the sign.
    text = re.sub(r"(?im)^(#BPM[0-9A-Z]{2} )-", r"\1", text)
    if cfg["mine"] is not None:
        text = set_mines(text, cfg["mine"])
    total_kind = ""
    total = None
    if name == "B2":
        total_kind = B2_KINDS[args.total_kind]
        total = rng.choice(TOTAL_KINDS[total_kind])
        text = set_total(text, total)
    data_bytes = text.encode("cp932")
    # The B2 shards differ by the kind of writing, so it is part of their ids.
    kind_part = f"-{args.total_kind}" if name == "B2" else ""
    case_id = f"{name}-{args.seed}{kind_part}-{index:05d}"
    path = out / "cases" / f"{case_id}.bms"
    path.write_bytes(data_bytes)
    keymode = lr2_scan_keymode(data_bytes)
    total_lines = total if total is not None else [x for x in text.split("\r\n") if x.upper().startswith("#TOTAL")]
    seed = rng.randint(1, 0x7ffe)
    arrange = rng.choice(cfg["arranges"])
    arrange_2p = rng.choice(cfg["arranges"]) if keymode >= 10 else "Normal"
    if name == "E":
        # Every 1P option with every 2P option a single play may have left from a DP.
        arrange, arrange_2p = ARRANGE_NAMES[index % 4], ARRANGE_NAMES[(index // 4) % 4]
    row = {"id": case_id, "set": name, "keymode": keymode, "total_kind": total_kind,
           "total_lines": " | ".join(total_lines), "gauge": cfg["gauge"], "gas": cfg["gas"], "bottom": cfg["bottom"],
           "arrange": arrange, "arrange_2p": arrange_2p, "lr2_seed": seed,
           "oracle_gauges": " ".join(map(str, cfg.get("oracle_gauges", [])))}
    battle = None
    if name == "D":
        opponent = ARRANGE_NAMES[index % 4]
        replication = REPLICATIONS[(index // 4) % 4]
        opponent_seed = rng.randint(1, 0x7ffe)
        row.update(battle_arrange=opponent, replication=replication)
        notes, reason = arranged_notes(args, str(path), keymode, opponent, "Normal", opponent_seed)
        if reason is None:
            lanes = playable_lanes(keymode)
            battle = {"arrange": opponent, "lr2_seed": opponent_seed, "replication": replication,
                      "edges": gen_edges(rng, notes, lanes)}
            # Where BMZ is expected to put the own side's notes, to aim the presses at them.
            own = {"RIVALCHART": (opponent, opponent_seed), "RIVALCHART MIRROR": (opponent, opponent_seed),
                   "RIVALOPTION": (opponent, seed), "NONE": (arrange, seed)}[replication]
            notes, reason = arranged_notes(args, str(path), keymode, own[0], "Normal", own[1])
    else:
        notes, reason = arranged_notes(args, str(path), keymode, arrange, arrange_2p, seed)
    if reason is not None:
        row["excluded"] = reason
        return row, None
    by_lane: dict = {}
    for lane, _, _, mine in notes:
        by_lane.setdefault(lane, []).append(mine > 0)
    row["mine_only_lanes"] = " ".join(str(k) for k, v in sorted(by_lane.items()) if all(v))
    row["mine_chart"] = int(any(mine > 0 for *_, mine in notes))
    kind, stop_ms, exit_ms = pick_end(rng, notes, cfg["ends"])
    edges = gen_edges(rng, notes, playable_lanes(keymode))
    if battle and battle["replication"] == "RIVALCHART MIRROR":
        edges = mirrored_edges(edges, keymode)
        edges.sort(key=lambda e: (e[0], e[2]))
    row.update(end_kind=kind, stop_ms=stop_ms, exit_ms=exit_ms)
    request = {"id": case_id, "chart": path.as_posix(), "lr2_seed": seed, "arrange": arrange,
               "arrange_2p": arrange_2p, "gauge": cfg["gauge"], "gas": cfg["gas"], "bottom": cfg["bottom"],
               "edges": edges, "stop_ms": stop_ms, "exit_ms": exit_ms, "battle": battle}
    return row, request


def new_output_folder(path: str) -> Path:
    """The output folder, which must be new or empty: files that were there are never deleted."""
    out = Path(path).resolve()
    if out.exists() and (not out.is_dir() or any(out.iterdir())):
        raise SystemExit(f"{out} is not an empty folder; give a new or empty one, or remove it by hand")
    return out


def write_parity(args) -> int:
    out = new_output_folder(args.output)
    name = args.parity
    first = args.shard * args.count
    results: list[tuple[dict, dict | None]] = []
    if name in ("B1", "hand"):
        if name == "B1":
            writings = [(kind, lines) for kind, variants in TOTAL_KINDS.items() for lines in variants]
            items = [{"label": f"notes_{notes}", "text": set_total(counted_chart(notes), lines), "gauge": "Normal",
                      "stop_ms": None, "edges": [], "total_kind": kind, "total_lines": " | ".join(lines)}
                     for notes in B1_NOTES for kind, lines in writings]
        else:
            items = hand_cases()
        part = items[first:first + args.count]
        if not part:
            raise SystemExit(f"{name} has {len(items)} cases: none in shard {args.shard}")
        (out / "cases").mkdir(parents=True)
        for index, item in enumerate(part, first):
            case_id = f"{name}-{index:05d}"
            data_bytes = item["text"].encode("cp932")
            path = out / "cases" / f"{case_id}.bms"
            path.write_bytes(data_bytes)
            row = {"id": case_id, "set": name, "label": item["label"], "keymode": lr2_scan_keymode(data_bytes),
                   "total_kind": item.get("total_kind", ""), "total_lines": item.get("total_lines", ""),
                   "gauge": item["gauge"], "gas": "Off", "bottom": "AssistEasy", "arrange": "Normal",
                   "arrange_2p": "Normal", "lr2_seed": 1, "stop_ms": item["stop_ms"],
                   "end_kind": item.get("end_kind") or ("stop" if item["stop_ms"] else "full")}
            request = {"id": case_id, "chart": path.as_posix(), "lr2_seed": 1, "arrange": "Normal",
                       "gauge": item["gauge"], "edges": item["edges"], "stop_ms": item["stop_ms"]}
            results.append((row, request))
    else:
        (out / "cases").mkdir(parents=True)
        with ThreadPoolExecutor(args.jobs) as pool:
            results = list(pool.map(lambda i: parity_case(args, out, name, i), range(first, first + args.count)))
    with (out / "manifest.csv").open("w", encoding="utf-8", newline="") as handle:
        writer = csv.DictWriter(handle, MANIFEST)
        writer.writeheader()
        writer.writerows(row for row, _ in results)
    (out / "cases.jsonl").write_text("".join(json.dumps(r) + "\n" for _, r in results if r), encoding="utf-8")
    print(json.dumps({"set": name, "cases": len(results), "excluded": sum(1 for _, r in results if r is None)}))
    return 0


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--oracle", required=True)
    parser.add_argument("--runner", help="legacy_compare (not needed with --parity)")
    parser.add_argument("--output", required=True)
    parser.add_argument("--parity", choices=PARITY_SETS,
                        help="write one shard of the submission comparison instead of fuzzing")
    parser.add_argument("--shard", type=int, default=0, help="with --parity: cases shard*count onwards")
    parser.add_argument("--total-kind", type=int, choices=range(len(B2_KINDS)), default=0,
                        help="with --parity B2: which kind of #TOTAL writing")
    parser.add_argument("--keymodes", type=int, choices=KEYS, nargs="+", default=[5, 7, 7, 7, 10, 14, 14])
    parser.add_argument("--count", type=int, default=200)
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--jobs", type=int, default=8)
    parser.add_argument("--hang-timeout", type=float, default=30.0,
                        help="seconds after which an S-RANDOM load of the oracle counts as a hang")
    parser.add_argument("--course", action="store_true", help="play every chart as a course stage")
    parser.add_argument("--completed", action="store_true",
                        help="play well, so that course stages finish (implies --course)")
    parser.add_argument("--s-random-share", type=float, default=0.5,
                        help="share of the cases that get an S-RANDOM side")
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--dp-flip", action="store_true", help="flip every generated double chart")
    group.add_argument("--dp-matrix", type=int, nargs="+", metavar="LR2_SEED",
                       help="replace random charts and options with all 100 DP configurations per seed")
    args = parser.parse_args()
    args.course = args.course or args.completed
    if args.dp_matrix and not all(1 <= seed <= 0x7ffe for seed in args.dp_matrix):
        parser.error("--dp-matrix needs LR2 seeds from 1 to 32766")
    if args.parity:
        if args.shard < 0:
            parser.error("--shard must be non-negative")
        if args.count <= 0:
            parser.error("--count must be positive")
        return write_parity(args)
    if not args.runner:
        parser.error("--runner is required")
    out = new_output_folder(args.output)
    work = out / "cases"
    work.mkdir(parents=True)
    oracle = Path(args.oracle).resolve()
    runner = str(Path(args.runner).resolve())

    cases = []
    configurations = dp_matrix(args.dp_matrix) if args.dp_matrix else itertools.repeat(None, args.count)
    for i, config in enumerate(configurations):
        rng = random.Random(args.seed * 1_000_003 + i)
        if config:
            keymode = config["keymode"]
            text = (Path(__file__).with_name("cases") / f"dp_flip_{keymode}k" / "chart.bms").read_bytes()
        else:
            keymode = rng.choice(args.keymodes)
            text = gen_chart(rng, keymode)
            if args.completed:
                text = gentle_chart(rng, text)
            text = text.encode("ascii")
        suffix = ".pms" if keymode == 9 else ".bms"
        path = work / f"{i:05d}{suffix}"
        path.write_bytes(text)
        # The generator aims at `keymode`; LR2 decides it from the text.
        keymode = lr2_scan_keymode(text, suffix == ".pms")
        if config and config["keymode"] != keymode:
            raise ValueError(f"{path} was scanned as {keymode} keys")
        cases.append({"id": i, "rng": rng, "keymode": keymode, "path": str(path),
                      "md5": hashlib.md5(text).hexdigest(),
                      **(config or {"lr2_seed": rng.randint(1, 0x7ffe)})})

    # 1. Load with the NORMAL arrangement.
    chunks = [cases[j::args.jobs] for j in range(args.jobs)]

    def dump(chunk):
        reqs = []
        for c in chunk:
            c["dump"] = c["path"][:-4] + ".bmz-load.csv"
            reqs.append({"chart_path": c["path"], "replay_path": "", "md5": c["md5"],
                         "seed": c["lr2_seed"], "dump_path": c["dump"]})
        for c, r in zip(chunk, run_runner(runner, reqs)):
            c["dump_status"] = r

    with ThreadPoolExecutor(args.jobs) as pool:
        list(pool.map(dump, chunks))

    def load(c):
        text = f"chart {c['path']}\nkeymode {c['keymode']}\nrandom 0 0\nseed {c['lr2_seed']}\ngauge 0\nend 0\n"
        try:
            lines = run_oracle(oracle, text)
        except Exception as error:  # noqa: BLE001
            c["status"], c["reason"] = "oracle_error", str(error)
            return
        Path(c["path"][:-4] + ".oracle-load.csv").write_text("\n".join(lines), encoding="utf-8")
        if c["dump_status"].get("status") != "dumped":
            c["status"], c["reason"] = "bmz_error", c["dump_status"].get("reason")
            return
        if any(x.startswith("N,") and not all(map(finite, x.split(",")[3:5])) for x in lines):
            # LR2 itself cannot play it (BPM 0): times are infinite or NaN.
            c["status"] = "oracle_unplayable"
            return
        b = bmz_view(Path(c["dump"]))
        expected = {5: "K5", 7: "K7", 9: "K9", 10: "K10", 14: "K14"}[c["keymode"]]
        diffs = compare_load(oracle_view(lines), b)
        if b["header"].get("keymode") != expected:
            diffs.insert(0, f"keymode {expected} != {b['header'].get('keymode')}")
        c["load_diffs"] = diffs
        c["notes"] = [(int(f[1]), float(f[3]), float(f[4]), int(f[5]))
                      for f in (x.split(",") for x in lines) if f[0] == "N"]
        c["totalnotes"] = b["header"].get("totalnotes")
        c["status"] = "load_differs" if diffs else "loaded"

    with ThreadPoolExecutor(args.jobs) as pool:
        list(pool.map(load, cases))

    # 1b. Arrange the generated charts. A matrix case already has its options.
    for c in cases:
        if args.dp_matrix:
            continue
        rng = c["rng"]
        two_sides = c["keymode"] >= 10
        c["dpflip"] = int(two_sides and args.dp_flip)
        if c["keymode"] == 9:
            # Exercise the shared table, avoiding the out-of-range S-RANDOM draw in LR2.
            arrange, arrange_2p = rng.randrange(3), rng.randrange(3)
        elif rng.random() < args.s_random_share:
            arrange = 3 if two_sides and rng.random() < 0.3 else rng.choice([0, 1, 2, 3, 3])
            arrange_2p = rng.choice([0, 1, 2, 3, 3]) if two_sides else arrange
            if 3 not in (arrange, arrange_2p if two_sides else arrange):
                arrange = 3
        else:
            arrange = rng.choice([0, 1, 2])
            arrange_2p = rng.choice([0, 1, 2]) if two_sides else arrange
        if args.course:
            # OpenLR2 registers no keysound IDs for a course, so its S-RANDOM places
            # notes differently. That is chart loading, not the gauges under test.
            arrange, arrange_2p = min(arrange, 2), min(arrange_2p, 2)
        # randSC only means something for S-RANDOM (a replay with it set otherwise is not a valid LR2 one).
        randsc = rng.choice([0, 1]) if arrange == 3 else 0
        randsc_2p = rng.choice([0, 1]) if two_sides and arrange_2p == 3 else 0
        c["arrange"], c["arrange_2p"], c["randsc"], c["randsc_2p"] = arrange, arrange_2p, randsc, randsc_2p
        c["s_random"] = arrange == 3 or (two_sides and arrange_2p == 3)

    arranged_cases = [c for c in cases if c["status"] == "loaded" and
                      (args.dp_matrix or c["s_random"] or c["dpflip"])]
    chunks = [arranged_cases[j::args.jobs] for j in range(args.jobs)]

    def dump_s(chunk):
        reqs = []
        for c in chunk:
            c["sdump"] = c["path"][:-4] + ".bmz-s-load.csv"
            reqs.append({"chart_path": c["path"], "replay_path": "", "md5": c["md5"], "seed": c["lr2_seed"],
                         "dump_path": c["sdump"], "arrange": c["arrange"], "arrange_2p": c["arrange_2p"],
                         "randsc": c["randsc"], "randsc_2p": c["randsc_2p"], "dpflip": bool(c["dpflip"])})
        for c, r in zip(chunk, run_runner(runner, reqs)):
            c["sdump_status"] = r

    with ThreadPoolExecutor(args.jobs) as pool:
        list(pool.map(dump_s, chunks))

    def load_s(c):
        config = (c["arrange"], c["arrange_2p"], c["randsc"], c["randsc_2p"], c["dpflip"])
        try:
            lines = loader_oracle(oracle, {"path": c["path"], "keymode": c["keymode"]}, c["lr2_seed"], config,
                                  args.hang_timeout)
        except LoaderOracleHang:
            if not c["s_random"]:
                c["status"], c["reason"] = "oracle_error", "timeout without S-RANDOM"
            elif c["sdump_status"].get("status") == "would_not_terminate":
                c["status"] = "wont_terminate"
            else:
                c["status"] = "s_random_differs"
                c["load_diffs"] = [f"the oracle hangs but BMZ says {c['sdump_status'].get('status')} "
                                   f"{c['sdump_status'].get('reason')}"]
            return
        except Exception as error:  # noqa: BLE001
            c["status"], c["reason"] = "oracle_error", str(error)
            return
        status = c["sdump_status"].get("status")
        if status == "not_placed":
            c["status"] = "not_placed"
            return
        if status == "would_not_terminate":
            c["status"] = "s_random_differs" if c["s_random"] else "arrangement_differs"
            c["load_diffs"] = ["BMZ says would_not_terminate but the oracle finished"]
            return
        if status != "dumped":
            c["status"], c["reason"] = "bmz_error", c["sdump_status"].get("reason")
            return
        o, b = oracle_view(lines), bmz_view(Path(c["sdump"]))
        diffs = compare_load(o, b) + compare_order(o, b)
        if diffs:
            Path(c["path"][:-4] + ".oracle-s-load.csv").write_text("\n".join(lines), encoding="utf-8")
            c["status"] = "s_random_differs" if c["s_random"] else "arrangement_differs"
            c["load_diffs"] = diffs[:8]

    with ThreadPoolExecutor(args.jobs) as pool:
        list(pool.map(load_s, arranged_cases))

    # 2. Play with the chosen arrangement, gauge and key edges.
    # A chart with no notes is not played: OpenLR2 leaves its judge widths at 0,
    # so only its mines would be judged, against a width it never set.
    playable = [c for c in cases if c["status"] == "loaded" and c["notes"] and c["totalnotes"] != "0"]
    for c in playable:
        rng = c["rng"]
        keys = 7 if c["keymode"] in (7, 14) else 5
        lanes = list(range(0, keys + 1)) + (list(range(10, 11 + keys)) if c["keymode"] >= 10 else [])
        if c["keymode"] == 9:
            lanes = list(range(1, 10))
        c["gauge"] = rng.choice([0, 1, 2, 3])
        if args.course:
            c["course"] = rng.choice(["grade", "other"])
            if c["course"] == "grade" and c["gauge"] == 3:
                c["gauge"] = 0
            if rng.random() < (0.3 if args.completed else 0.5):
                c["start_hp"] = random_course_hp(rng, c["gauge"])
        # DP comparisons use the same fixed key (none) as both loader dumps.
        can_fix = not (args.dp_matrix or c["dpflip"]) and c["keymode"] != 9
        fixed = rng.choice([0] * 3 + list(range(1, keys + 1))) if can_fix and 2 in (c["arrange"], c["arrange_2p"]) else 0
        arranged = (c["arrange"], c["lr2_seed"], c["gauge"], fixed, c["arrange_2p"],
                    c["randsc"], c["randsc_2p"], c["dpflip"])
        # Edges are generated against the arranged lanes, so ask the oracle where the notes are.
        replay = replay_bytes([], *arranged)
        try:
            lines = run_oracle(oracle, oracle_input(c["path"], replay, c["keymode"]) + "end 0\n")
        except Exception as error:  # noqa: BLE001
            c["status"], c["reason"] = "oracle_error", str(error)
            continue
        notes = [(int(f[1]), float(f[3]), float(f[4]), int(f[5]))
                 for f in (x.split(",") for x in lines) if f[0] == "N"]
        by_lane: dict = {}
        for lane, _, _, mine in notes:
            by_lane.setdefault(lane, []).append(mine > 0)
        # OpenLR2 judges the empty buffer slots after a lane of only mines (see README).
        c["mine_only_lanes"] = sorted(k for k, v in by_lane.items() if all(v))
        edges = gen_edges(rng, notes, lanes, args.completed)
        c["replay"] = c["path"][:-4] + ".lr2rep"
        Path(c["replay"]).write_bytes(replay_bytes(edges, *arranged))
        c["edges"] = len(edges)
        c["edge_list"], c["arranged"] = edges, arranged
    playable = [c for c in playable if "replay" in c]
    chunks = [playable[j::args.jobs] for j in range(args.jobs)]

    def play_bmz(chunk):
        reqs = []
        for c in chunk:
            c["bmz_play"] = c["path"][:-4] + ".bmz-play.csv"
            reqs.append({"chart_path": c["path"], "replay_path": c["replay"], "md5": c["md5"],
                         "oracle_output_path": c["bmz_play"], **course_request(c)})
        for c, r in zip(chunk, run_runner(runner, reqs)):
            c["play_status"] = r

    with ThreadPoolExecutor(args.jobs) as pool:
        list(pool.map(play_bmz, chunks))

    def course_load_differs(c):
        """OpenLR2 does not load a course stage exactly as a single song: the
        order of nearby objects in a lane and the note count can differ. BMZ loads
        both as a single song."""
        base = oracle_input(c["path"], Path(c["replay"]).read_bytes(), c["keymode"])
        loads = []
        for extra in ("", course_lines({"course": c["course"]})):
            lines = run_oracle(oracle, base + extra + "objects 1\nend 0\n")
            loads.append([line for line in lines if line.startswith(("N,", "T,", "H,totalnotes,"))])
        return loads[0] != loads[1]

    def compare_on_single_load(c, course_diff):
        """The loads differ, so compare the gauges on the notes BMZ plays: the
        oracle loads the single song and uses the course's damage table. HARD
        damage comes from the course's note count, so BMZ gets that count."""
        c["play_diff"] = course_diff
        try:
            text = oracle_input(c["path"], Path(c["replay"]).read_bytes(), c["keymode"])
            lines = run_oracle(oracle, text + course_lines(c) + "single_load 1\n")
            header = dict(line.split(",")[1:3] for line in lines if line.startswith("H,"))
            bmz = c["bmz_play"]
            if header["coursenotes"] != header["totalnotes"]:
                bmz = c["path"][:-4] + ".bmz-notes.csv"
                run_runner(runner, [{"chart_path": c["path"], "replay_path": c["replay"], "md5": c["md5"],
                                     "oracle_output_path": bmz, "gauge_notes": int(header["coursenotes"]),
                                     **course_request(c)}])
            diff = compare_play(parse(lines), parse(Path(bmz).read_text(encoding="utf-8").splitlines()),
                                0.0, (0, 1, 2) if c["course"] == "grade" else (0, 1, 2, 3))
        except Exception as error:  # noqa: BLE001
            c["status"], c["reason"] = "course_load_unjudged", str(error)
            return
        if diff["equal"]:
            c["status"] = "course_load_differs"
        else:
            c["status"] = "play_differs"
            c["play_diff"] = {k: v for k, v in diff.items() if v}

    def play(c):
        try:
            text = oracle_input(c["path"], Path(c["replay"]).read_bytes(), c["keymode"]) + course_lines(c)
            lines = run_oracle(oracle, text)
        except Exception as error:  # noqa: BLE001
            # Reading past a lane buffer can also crash OpenLR2 (heap corruption).
            undefined = c["play_status"].get("lr2_undefined")
            c["status"], c["reason"] = "oracle_undefined" if undefined else "oracle_error", str(error)
            return
        Path(c["path"][:-4] + ".oracle-play.csv").write_text("\n".join(lines), encoding="utf-8")
        if not Path(c["bmz_play"]).is_file() or c["play_status"].get("status") == "unsupported_or_error":
            reason = c["play_status"].get("reason") or c["play_status"].get("status") or "missing output"
            # Synthetic tempo extremes; the runner caps plays at one hour.
            c["status"] = "skipped_over_one_hour" if "one-hour" in reason else "bmz_play_error"
            c["reason"] = reason
            return
        try:
            o = parse(lines)
        except ValueError as error:
            # OpenLR2 wrote past a lane buffer and corrupted its own output.
            undefined = c["play_status"].get("lr2_undefined")
            c["status"] = "oracle_undefined" if undefined else "oracle_error"
            c["reason"] = f"unreadable oracle output: {error}"
            return
        b = parse(Path(c["bmz_play"]).read_text(encoding="utf-8").splitlines())
        diff = compare_play(o, b, 0.0, (0, 1, 2) if c.get("course") == "grade" else (0, 1, 2, 3))
        c["final_hp"] = o["R"].get("R.hp")
        c["judgements"] = len(o["J"])
        c["closed"] = bool(o["E"]) and o["E"][1] == "closed"
        if c["play_status"].get("lr2_undefined"):
            # OpenLR2 read past a lane buffer (see legacy/cap.rs): its result is undefined.
            c["status"] = "oracle_undefined"
            if not diff["equal"]:
                c["play_diff"] = {k: v for k, v in diff.items() if v}
        elif not diff["equal"] and "course" in c and course_load_differs(c):
            compare_on_single_load(c, {k: v for k, v in diff.items() if v})
        elif not diff["equal"]:
            c["status"] = "play_differs_mine_only_lane" if c["mine_only_lanes"] else "play_differs"
            c["play_diff"] = {k: v for k, v in diff.items() if v}
        else:
            c["status"] = "equal"

    with ThreadPoolExecutor(args.jobs) as pool:
        list(pool.map(play, playable))

    # 3. Chain course stages: the second chart of a pair continues the first
    # one's course, gauge and HP.
    chained = []
    if args.course:
        for first, second in zip(playable[::2], playable[1::2]):
            hp = first.get("final_hp")
            if first["status"] != "equal" or second["status"] != "equal" or not hp or hp[first["gauge"]] < 2.0:
                continue
            arranged = (*second["arranged"][:2], first["gauge"], *second["arranged"][3:])
            stage = {**second, "course": first["course"], "gauge": first["gauge"], "start_hp": hp}
            stage["replay"] = second["path"][:-4] + ".stage2.lr2rep"
            Path(stage["replay"]).write_bytes(replay_bytes(second["edge_list"], *arranged))
            chained.append((second, stage))
        stages = [stage for _, stage in chained]
        play_bmz(stages)
        with ThreadPoolExecutor(args.jobs) as pool:
            list(pool.map(play, stages))
        for second, stage in chained:
            if stage["status"] != "equal":
                second["status"], second["play_diff"] = stage["status"], stage.get("play_diff")

    rows, counts = [], {}
    for c in cases:
        if c["status"] == "loaded":
            c["status"] = "equal_no_notes"
        counts[c["status"]] = counts.get(c["status"], 0) + 1
        row = {k: c.get(k) for k in ("id", "keymode", "md5", "lr2_seed", "status", "reason", "load_diffs",
                                     "gauge", "arrange", "arrange_2p", "randsc", "randsc_2p", "dpflip",
                                     "mine_only_lanes", "edges", "judgements", "closed", "play_diff",
                                     "course", "start_hp")}
        rows.append({k: v for k, v in row.items() if v not in (None, [])})
    for c in cases:  # keep only failing cases' files
        if c["status"] in ("equal", "equal_no_notes", "wont_terminate", "not_placed"):
            for f in work.glob(f"{c['id']:05d}.*"):
                f.unlink()
    s_cases = [c for c in arranged_cases if c["s_random"]]
    summary = {"cases": len(cases), "seed": args.seed, "statuses": counts,
               "dp_flip_cases": sum(c["dpflip"] for c in cases),
               "arranged_loads": len(arranged_cases),
               "s_random_cases": len(s_cases),
               "s_random_loads_compared": sum(1 for c in s_cases if "sdump_status" in c),
               "judgements": sum(c.get("judgements", 0) for c in cases),
               **({"course_plays": {name: sum(c.get("course") == name and "replay" in c for c in cases)
                                    for name in ("grade", "other")},
                   # Stages that matched and played to the end without closing.
                   "completed_stages": completed_counts(c for c in cases if "replay" in c),
                   "completed_second_stages": completed_counts(stage for _, stage in chained),
                   "chained_stages": len(chained),
                   "chained_judgements": sum(stage.get("judgements", 0) for _, stage in chained),
                   "chained_closed": sum(bool(stage.get("closed")) for _, stage in chained)}
                  if args.course else {}),
               "closed_plays": sum(bool(c.get("closed")) for c in cases),
               "mines_loaded": sum(sum(1 for n in c.get("notes", []) if n[3] > 0) for c in cases),
               "lns_loaded": sum(sum(1 for n in c.get("notes", []) if n[2] > n[1]) for c in cases)}
    (out / "results.jsonl").write_text("\n".join(json.dumps(r, ensure_ascii=False) for r in rows), encoding="utf-8")
    (out / "summary.json").write_text(json.dumps(summary, indent=2), encoding="utf-8")
    print(json.dumps(summary))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
