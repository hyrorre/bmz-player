"""The verdicts of the LR2 IR submission comparison, with a faked oracle and BMZ export."""

import contextlib
import copy
import csv
import hashlib
import io
import json
import sys
import tempfile
import unittest
from argparse import Namespace
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).parent))
import fuzz  # noqa: E402
import submission_vs_oracle as svo  # noqa: E402

ARGS = Namespace(oracle="oracle", hang_timeout=1.0)
# Columns of an `X` line and of `R,total` (openlr2_oracle.cpp `print_stats_line`).
COLUMNS = ("epg", "lpg", "egr", "lgr", "egd", "lgd", "ebd", "lbd", "epr", "lpr", "cb", "fast", "slow", "notes")
COLUMN = {("pgreat", "fast"): 0, ("pgreat", "slow"): 1, ("great", "fast"): 2, ("great", "slow"): 3,
          ("good", "fast"): 4, ("good", "slow"): 5, ("bad", "fast"): 6, ("bad", "slow"): 7,
          ("empty_poor", ""): 8, ("poor", ""): 9}


def side(judge: str, offset: int) -> str:
    """OpenLR2's side of a press at `offset` (`isFast = offset < 0`)."""
    return "" if judge in ("poor", "empty_poor") else "fast" if offset < 0 else "slow"


def oracle_lines(judged: list, *, notes: list, clear: int = 3, closed: bool = False, hp=(100, 100, 100, 100),
                 gauge: int = 0, note_current: int | None = None, totalnotes: int | None = None,
                 minbp: int = 0) -> list[str]:
    """The oracle's output for `judged`: (ms, lane, judge, offset) in the order OpenLR2 judged."""
    counts = [[0] * len(COLUMNS) for _ in range(20)]
    total = [0] * len(COLUMNS)
    lines = [f"N,{lane},0,{ms},{end[0] if end else ms},{mine},0,1" for lane, ms, mine, *end in notes]
    for ms, lane, judge, offset in judged:
        column = COLUMN[judge, side(judge, offset)]
        counts[lane][column] += 1
        total[column] += 1
        lines.append(f"X,{ms},{lane}," + ",".join(map(str, counts[lane])))
    scored = sum(1 for j in judged if j[2] != "empty_poor")
    note_current = scored if note_current is None else note_current
    totalnotes = note_current if totalnotes is None else totalnotes
    pg, gr, gd, bd = (sum(1 for j in judged if j[2] == name) for name in svo.JUDGES)
    pr = sum(1 for j in judged if j[2] in ("poor", "empty_poor"))
    combo = sum(1 for j in judged if j[2] in ("pgreat", "great", "good"))
    lines += ["S,9000," + ",".join(map(str, (*hp, 0, 0))),
              f"E,9000,{'closed' if closed else 'end'}",
              "R,total," + ",".join(map(str, total + [totalnotes])),
              "R,hp," + ",".join(map(str, (*hp, 0, 0))),
              f"R,lr2ir,{clear},{2 * pg + gr},{pg},{gr},{gd},{bd},{pr},{combo},{minbp},{totalnotes},{note_current}",
              "R,save,1", "R,mines,0", f"R,gas,{gauge},{gauge},{gauge},{clear}"]
    return lines


def export(events: list, *, clear: str = "Normal", min_bp: int = 0, totalnotes: int | None = None,
           gauge: str = "Normal", **extra) -> dict:
    """BMZ's export whose submitted values follow from `events` as score.rs counts them."""
    judges = {s: {name: 0 for name in svo.ALL_JUDGES} for s in ("fast", "slow")}
    for _, _, judge, offset in events:
        judges[svo.side_of(judge, offset)][judge] += 1
    both = {name: judges["fast"][name] + judges["slow"][name] for name in svo.ALL_JUDGES}
    scored = sum(both[name] for name in svo.ALL_JUDGES[:-1])
    combo = both["pgreat"] + both["great"] + both["good"]
    notes = scored if totalnotes is None else totalnotes
    result = {"clear": clear, "ex_score": 2 * both["pgreat"] + both["great"], "judges": judges, "min_bp": min_bp,
              "min_cb": max(notes - scored, 0), "max_combo": combo, "notes": notes, "pass_notes": min(scored, notes)}
    return {"id": "case", "submission": {"result": result, "rule": {"gauge": gauge}, "chart": {}, "play_options": {}},
            "sent_clear": clear, "state": "Finished", "manually_stopped": False, "gauges": [], "mine_hits": 0,
            "judge_events": events, "lr2_seed": 1} | extra


def row(**extra) -> dict:
    return {"id": "case", "set": "A", "keymode": "7", "gauge": "Normal", "gas": "Off", "bottom": "AssistEasy",
            "arrange": "Normal", "arrange_2p": "Normal", "lr2_seed": "1", "excluded": "", "mine_only_lanes": ""} | extra


CHART = b"#TITLE regression chart\n"


def judge(case_row: dict, bmz: dict | None, presses: list, lines: list[str] | tuple | Exception, *,
          fill_sha: bool = True) -> dict:
    """`judge_case` with the oracle giving `lines` for a play of `presses`: (ms, lane).

    The chart is a small file of its own. The chart.sha256 of BMZ's export, and of its solo, is the
    hash of that file unless the test gives one; `fill_sha=False` leaves an absent one absent. An
    export without gauges gets the gauges that OpenLR2's HP in `lines` shows (`shown_gauges`).
    A tuple of outputs answers the oracle's runs in turn, one for each condition of the case.
    """
    with tempfile.TemporaryDirectory() as d:
        chart = Path(d) / "chart.bms"
        chart.write_bytes(CHART)
        if bmz is not None and "error" not in bmz:
            for play in filter(None, (bmz, bmz.get("solo"))):
                if fill_sha:
                    play["submission"]["chart"].setdefault("sha256", hashlib.sha256(CHART).hexdigest())
                if not play.get("gauges"):
                    play["gauges"] = shown_gauges(lines)["gauges"]
        request = {"id": "case", "chart": str(chart), "edges": sorted([ms, lane, 1] for ms, lane in presses)}

        answers = iter(lines) if isinstance(lines, tuple) else None
        if answers:
            lines = lines[0]

        def run_oracle(*_):
            if answers:
                return next(answers)
            if isinstance(lines, Exception):
                raise lines
            return lines

        with mock.patch.object(svo, "run_oracle", run_oracle):
            return svo.judge_case(ARGS, case_row, request, bmz)


def main_of(module, *argv) -> tuple[int, str]:
    out = io.StringIO()
    with mock.patch.object(sys, "argv", [module.__name__, *map(str, argv)]), contextlib.redirect_stdout(out):
        code = module.main()
    return code, out.getvalue()


def write_hand(folder: Path) -> None:
    main_of(fuzz, "--parity", "hand", "--oracle", "oracle", "--output", folder)


def item_names(result: dict) -> list[str]:
    return [item[0] for item in result["diffs"]]


def exits(module, *argv) -> tuple[int | str | None, str]:
    """The code of the SystemExit that `module.main` ends with (None if it did not exit), and what it
    printed before."""
    out = io.StringIO()
    with mock.patch.object(sys, "argv", [module.__name__, *map(str, argv)]), contextlib.redirect_stdout(out):
        try:
            module.main()
        except SystemExit as error:
            return error.code, out.getvalue()
    return None, out.getvalue()


def manifest_rows(folder: Path) -> list[dict]:
    with (folder / "manifest.csv").open(encoding="utf-8", newline="") as handle:
        return list(csv.DictReader(handle))


def case_files(folder: Path) -> dict:
    """The name and bytes of each chart of a folder."""
    return {path.name: path.read_bytes() for path in (folder / "cases").iterdir()}


def sealed(export_dict: dict, chart: Path) -> dict:
    """The export with the SHA-256 of the chart it was played from."""
    export_dict["submission"]["chart"]["sha256"] = hashlib.sha256(chart.read_bytes()).hexdigest()
    return export_dict


GAUGE_TYPES = ("AssistEasy", "Easy", "Normal", "Hard", "ExHard", "Hazard")


def gauges(*entries) -> dict:
    """BMZ's gauges of a play: `entries` as (type, value, qualified); the others are at 0, not qualified."""
    listed = {t: {"type": t, "value": v, "qualified": q} for t, v, q in entries}
    return {"gauges": [listed.get(t, {"type": t, "value": 0.0, "qualified": False}) for t in GAUGE_TYPES]}


def shown_gauges(lines) -> dict:
    """BMZ's gauges at the end of a play that OpenLR2 ends with the HP of its `S` line: what
    compare_values expects, so that the gauge values of the case do not differ."""
    hp = [0.0] * 4
    for line in lines if isinstance(lines, list) else []:
        if line.startswith("S,"):
            hp = [float(x) for x in line.split(",")[2:6]]
    shown = {"Normal": hp[0], "Hard": hp[1] if hp[1] >= 2 else 0.0, "Hazard": hp[2] if hp[2] >= 2 else 0.0,
             "Easy": hp[3]}
    return gauges(*((name, value, False) for name, value in shown.items()))


def hand_results(folder: Path, status: str = "equal") -> list[dict]:
    """One result for each case of a hand folder, as `run` writes them."""
    return [{"id": row["id"], "set": "hand", "status": status, "reason": ""} for row in svo.read_shard(folder)[0]]


def write_results(folder: Path, items: list[dict]) -> None:
    (folder / "results.jsonl").write_text("".join(json.dumps(item) + "\n" for item in items), encoding="utf-8")


class OutputFolderTests(unittest.TestCase):
    def test_a_folder_with_files_is_refused_and_keeps_them(self):
        for mode in (["--parity", "hand"], ["--runner", "runner"]):
            for name in ("notes.txt", "manifest.csv"):
                with self.subTest(mode=mode, name=name), tempfile.TemporaryDirectory() as d:
                    kept = Path(d) / "cases" / name
                    kept.parent.mkdir()
                    kept.write_text("mine", encoding="utf-8")
                    (Path(d) / name).write_text("mine", encoding="utf-8")
                    before = sorted(Path(d).rglob("*"))
                    with self.assertRaisesRegex(SystemExit, "empty folder"):
                        main_of(fuzz, *mode, "--oracle", "oracle", "--output", d)
                    self.assertEqual(sorted(Path(d).rglob("*")), before)
                    self.assertEqual(kept.read_text(encoding="utf-8"), "mine")

    def test_a_file_is_refused(self):
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / "file"
            path.write_text("mine", encoding="utf-8")
            with self.assertRaises(SystemExit):
                fuzz.new_output_folder(str(path))
            self.assertEqual(path.read_text(encoding="utf-8"), "mine")

    def test_an_empty_or_new_folder_is_accepted(self):
        with tempfile.TemporaryDirectory() as d:
            for folder in (Path(d), Path(d) / "new" / "shard"):
                with self.subTest(folder=folder):
                    write_hand(folder)
                    self.assertTrue((folder / "manifest.csv").is_file())
                    for path in sorted(folder.rglob("*"), reverse=True):
                        path.unlink() if path.is_file() else path.rmdir()


class FastSlowTests(unittest.TestCase):
    def test_a_late_great_with_fast_and_slow_swapped_is_a_difference(self):
        events = [[2030, 1, "great", 30]]
        bmz = export(events)
        judges = bmz["submission"]["result"]["judges"]
        judges["fast"], judges["slow"] = judges["slow"], judges["fast"]
        lines = oracle_lines(events, notes=[(1, 2000, 0)])
        self.assertEqual(judge(row(), bmz, [(2030, 1)], lines)["status"], "error")
        # Events that agree with the swapped counts are not OpenLR2's.
        early = export([[2030, 1, "great", -30]])
        result = judge(row(), early, [(2030, 1)], lines)
        self.assertEqual(result["status"], "diff")
        self.assertIn(["events", 2030, 1, ["great fast"], ["great slow"]], result["diffs"])
        self.assertIn("fast_slow", item_names(result))

    def test_a_press_at_offset_0_is_known(self):
        events = [[2000, 1, "pgreat", 0]]
        result = judge(row(), export(events), [(2000, 1)], oracle_lines(events, notes=[(1, 2000, 0)]))
        self.assertEqual((result["status"], result["reason"]), ("known", "zero_offset_is_fast_in_bmz"))
        self.assertEqual(item_names(result), ["fast_slow_zero_offset"])

    def test_a_tap_at_zero_ms_has_no_extra_poll(self):
        for end, ms, status in ((0, 0, "known"), (0, 1, "diff"), (-1, 1, "diff")):
            with self.subTest(end=end, ms=ms):
                events = [[ms, 1, "pgreat", 0]]
                result = judge(row(), export(events), [(0, 1)], oracle_lines(events, notes=[(1, 0, 0, end)]))
                self.assertEqual(result["status"], status)
                if ms == 1:
                    self.assertIn("zero_offset_without_note", item_names(result))

    def test_an_ln_within_one_millisecond_still_gets_the_next_poll(self):
        # C3-1-00371: both times truncate to 0 ms, but OpenLR2 compares them before truncation.
        for end, ms, status in ((0.27, 1, "known"), (0.27, 2, "diff"), (0.24, 1, "diff")):
            with self.subTest(end=end, ms=ms):
                events = [[ms, 3, "pgreat", 0]]
                lines = oracle_lines(events, notes=[(3, 0.24, 0, end)])
                self.assertEqual(judge(row(), export(events), [(0, 3)], lines)["status"], status)

    def test_an_ln_end_from_a_head_at_offset_0_is_known(self):
        events = [[3001, 1, "pgreat", 0]]
        for note, status in (((1, 2000, 0, 3000), "known"), ((1, 2000, 0), "diff"), ((1, 2000, 0, 2900), "diff")):
            with self.subTest(note=note):
                result = judge(row(), export(events), [(2000, 1)], oracle_lines(events, notes=[note]))
                self.assertEqual(result["status"], status)

    def test_an_ln_end_from_a_late_head_is_not_taken_as_zero(self):
        head_late = [[3001, 1, "pgreat", 5]]
        lines = oracle_lines(head_late, notes=[(1, 2000, 0, 3000)])
        self.assertEqual(judge(row(), export(head_late), [(2005, 1)], lines)["status"], "equal")
        result = judge(row(), export([[3001, 1, "pgreat", 0]]), [(2005, 1)], lines)
        self.assertEqual(result["status"], "diff")
        self.assertIn("zero_offset_without_note", item_names(result))

    def test_equal_totals_with_other_events_are_a_difference(self):
        events = [[2010, 1, "pgreat", 10], [2510, 2, "pgreat", -10]]
        moved = [[2010, 2, "pgreat", 10], [2510, 1, "pgreat", -10]]
        lines = oracle_lines(events, notes=[(1, 2000, 0), (2, 2520, 0)])
        result = judge(row(), export(moved), [(2010, 1), (2510, 2)], lines)
        self.assertEqual((result["status"], item_names(result)), ("diff", ["events"]))

    def test_a_late_press_at_the_ms_of_the_next_note_is_not_at_offset_0(self):
        lines = oracle_lines([[2030, 1, "great", 30]], notes=[(1, 2000, 0), (1, 2030, 0)], totalnotes=2)
        bmz = export([[2030, 1, "great", 0]], totalnotes=2)
        self.assertIn("zero_offset_without_note", item_names(judge(row(), bmz, [(2030, 1)], lines)))

    def test_a_zero_event_without_a_note_at_that_ms_is_a_difference(self):
        events = [[2000, 1, "pgreat", 0]]
        lines = oracle_lines(events, notes=[(1, 1999, 0)])
        result = judge(row(), export(events), [(2000, 1)], lines)
        self.assertEqual(result["status"], "diff")
        self.assertIn("zero_offset_without_note", item_names(result))
        self.assertIn("fast_slow", item_names(result))


class GasTests(unittest.TestCase):
    def case(self, lamp: str, clear: int, hp: tuple, gauge: int) -> dict:
        events = [[2010, 1, "pgreat", 10]]
        lines = oracle_lines(events, notes=[(1, 2000, 0)], clear=clear, hp=hp, gauge=gauge, totalnotes=2)
        case_row = row(set="C6", gauge="Hard", gas="BestClear", bottom="Normal")
        bmz = export(events, clear=lamp, totalnotes=2)
        bmz["submission"]["result"]["min_cb"] = 1
        return judge(case_row, bmz, [(2010, 1)], lines)

    def test_a_lower_lamp_the_bottom_gauge_explains_is_known(self):
        # OpenLR2 ends on EASY, below BMZ's bottom gauge.
        result = self.case("Failed", 2, (70, 0, 0, 90), 3)
        self.assertEqual((result["status"], result["reason"]), ("known", "gas_mode_limits_the_gauge"))
        self.assertEqual(result["lamps"], ["lower"])

    def test_a_lower_lamp_without_that_explanation_is_a_difference(self):
        # GROOVE is allowed and cleared, so BMZ's FAILED is not the limit of its mode.
        result = self.case("Failed", 3, (90, 0, 0, 90), 0)
        self.assertEqual((result["status"], item_names(result)), ("diff", ["gas_lamp"]))

    def test_a_higher_lamp_is_a_difference(self):
        result = self.case("Hard", 3, (90, 0, 0, 90), 0)
        self.assertEqual((result["status"], item_names(result)), ("diff", ["clear"]))

    def test_assist_easy_must_send_failed_even_when_openlr2_clears_hard(self):
        events = [[2150, 1, "bad", 150], [2401, 1, "pgreat", 1]]
        presses = [(2150, 1), (2401, 1)]
        lines = oracle_lines(events, notes=[(1, 2000, 0), (1, 2400, 0)], clear=4, hp=(61, 40.1, 0, 70.8),
                             gauge=1, minbp=1)
        case_row = row(set="C3", gauge="Normal", gas="SelectToUnder")
        bmz = export(events, clear="LightAssistEasy", sent_clear="Failed", gauge="AssistEasy", min_bp=1,
                     **gauges(("Hard", 40.1, True), ("Normal", 61, False), ("Easy", 70.8, False),
                              ("AssistEasy", 70.8, True)))
        result = judge(case_row, bmz, presses, lines)
        self.assertEqual((result["status"], result["reason"]), ("known", "gas_mode_limits_the_gauge"))
        # Sending HARD would agree with OpenLR2 but contradict BMZ's own lamp.
        result = judge(case_row, bmz | {"sent_clear": "Hard"}, presses, lines)
        self.assertEqual((result["status"], item_names(result)), ("diff", ["assist_easy_but_not_failed"]))

    def test_nothing_explains_a_lower_lamp_in_c1_and_c2(self):
        events = [[2010, 1, "pgreat", 10]]
        for name, gauge, mode in (("C1", "AutoShift", "Off"), ("C2", "Normal", "BestClear")):
            for closed in (True, False):
                with self.subTest(name=name, closed=closed):
                    lines = oracle_lines(events, notes=[(1, 2000, 0)], clear=5, hp=(20, 0, 0, 20), closed=closed)
                    bmz = export(events, clear="Failed", gauge="AssistEasy", state="Failed" if closed else "Finished")
                    result = judge(row(set=name, gauge=gauge, gas=mode), bmz, [(2010, 1)], lines)
                    self.assertEqual(result["status"], "diff")

    def test_the_allowed_gauges_of_each_mode(self):
        # OpenLR2: 0 GROOVE, 1 HARD, 2 DEATH, 3 EASY.
        for mode, start, bottom, allowed in (
                ("SelectToUnder", 1, "AssistEasy", {3, 0, 1}), ("HardToGroove", 2, "AssistEasy", {2, 0}),
                ("HardToGroove", 3, "AssistEasy", {3}), ("Continue", 1, "AssistEasy", {1}),
                ("BestClear", 1, "Normal", {0, 1, 2}), ("BestClear", 0, "Easy", {3, 0, 1, 2})):
            with self.subTest(mode=mode, start=start, bottom=bottom):
                self.assertEqual(svo.gas_allowed_gauges(mode, start, bottom), allowed)


class KnownShapeTests(unittest.TestCase):
    def test_a_closed_full_combo_is_full_combo_in_both(self):
        events = [[2010, 1, "pgreat", 10]]
        lines = oracle_lines(events, notes=[(1, 2000, 0)], clear=5, closed=True)
        for lamp, status in (("FullCombo", "equal"), ("Failed", "diff")):
            with self.subTest(lamp=lamp):
                bmz = export(events, clear=lamp, state="Failed")
                self.assertEqual(judge(row(), bmz, [(2010, 1)], lines)["status"], status)

    def test_a_play_without_a_good_only_needs_bmz_to_keep_no_record(self):
        events = [[2010, 1, "bad", 10]]
        lines = oracle_lines(events, notes=[(1, 2000, 0)], clear=1)
        for recorded, status in ((False, "unrecorded"), (True, "diff")):
            with self.subTest(recorded=recorded):
                bmz = export(events, clear="Max", recorded=recorded, refusal="no GOOD")
                if recorded:
                    del bmz["refusal"]
                self.assertEqual(judge(row(), bmz, [(2010, 1)], lines)["status"], status)

    def test_no_order_of_the_conditions_hides_a_difference(self):
        # C1 compares two gauges. OpenLR2 records under one of them and not under the other.
        events = [[2010, 1, "pgreat", 10]]
        saved = oracle_lines(events, notes=[(1, 2000, 0)], clear=5)
        unsaved = oracle_lines([[2010, 1, "bad", 10]], notes=[(1, 2000, 0)], clear=1)
        for recorded in (False, True):
            for order in ((saved, unsaved), (unsaved, saved)):
                with self.subTest(recorded=recorded, saved_first=order[0] is saved):
                    bmz = export(events, clear="FullCombo", recorded=recorded)
                    bmz["submission"]["result"]["ex_score"] += 1
                    result = judge(row(set="C1", gauge="AutoShift"), bmz, [(2010, 1)], order)
                    self.assertEqual(result["status"], "diff")
                    self.assertIn("ex_score", item_names(result))
                    self.assertIn("recorded", item_names(result))

    def test_a_case_is_unrecorded_only_when_every_condition_is(self):
        events = [[2010, 1, "bad", 10]]
        unsaved = oracle_lines(events, notes=[(1, 2000, 0)], clear=1)
        for recorded, status in ((False, "unrecorded"), (True, "diff")):
            with self.subTest(recorded=recorded):
                bmz = export(events, clear="Failed", recorded=recorded)
                result = judge(row(set="C1", gauge="AutoShift"), bmz, [(2010, 1)], (unsaved, unsaved))
                self.assertEqual(result["status"], status)

    def test_freq_and_constant_are_only_in_refused_plays(self):
        events = [[2010, 1, "pgreat", 10]]
        lines = oracle_lines(events, notes=[(1, 2000, 0)])
        for options in ({"freq_semitones": 3}, {"constant_used": True}):
            for refusal, status in ((None, "error"), ("FREQ", "excluded")):
                with self.subTest(options=options, refusal=refusal):
                    bmz = export(events, refusal=refusal)
                    bmz["submission"]["play_options"] = options
                    self.assertEqual(judge(row(), bmz, [(2010, 1)], lines)["status"], status)

    def test_a_refused_play_is_not_compared(self):
        events = [[2010, 1, "pgreat", 10]]
        lines = oracle_lines(events, notes=[(1, 2000, 0)])
        result = judge(row(), export(events, clear="Failed", refusal="FREQ"), [(2010, 1)], lines)
        self.assertEqual((result["status"], result["reason"]), ("excluded", "refused: FREQ"))

    def test_more_processed_than_total_needs_the_exact_min_bp(self):
        events = [[2010, 1, "pgreat", 10], [2510, 1, "pgreat", 10]]
        lines = oracle_lines(events, notes=[(1, 2000, 0), (1, 2500, 0)], clear=1, totalnotes=1, minbp=-1)
        for min_bp, status in ((0, "known"), (1, "diff")):
            with self.subTest(min_bp=min_bp):
                bmz = export(events, clear="Failed", min_bp=min_bp, totalnotes=1)
                bmz["submission"]["result"]["max_combo"] = 2
                result = judge(row(), bmz, [(2010, 1), (2510, 1)], lines)
                self.assertEqual(result["status"], status, result["diffs"])

    def test_a_chart_with_a_lane_of_mines_is_no_excuse_for_a_difference(self):
        events = [[2010, 1, "pgreat", 10]]
        lines = oracle_lines(events + [[2000, 3, "poor", 300]], notes=[(1, 2000, 0), (3, 2000, 1)])
        self.assertEqual(judge(row(mine_only_lanes="3"), export(events), [(2010, 1)], lines)["status"], "diff")

    def test_only_a_read_past_a_lane_buffer_found_by_bmz_is_undefined(self):
        crash = RuntimeError("oracle exit 0xc0000005: ")
        garbled = ["X,2000,1,1\ufffd"]
        for undefined, status in ((True, "excluded"), (False, "error")):
            for lines in (crash, garbled):
                with self.subTest(undefined=undefined, lines=lines), tempfile.TemporaryDirectory() as d:
                    folder = Path(d)
                    write_hand(folder)
                    charts = {i: Path(r["chart"]) for i, r in svo.read_shard(folder)[1].items()}
                    (folder / "bmz.jsonl").write_text("".join(
                        json.dumps(sealed(export([]), charts[i]) | {"id": i, "lr2_undefined": undefined}) + "\n"
                        for i in charts), encoding="utf-8")
                    with mock.patch.object(svo, "run_oracle", side_effect=crash if lines is crash else lambda *_: lines):
                        main_of(svo, "run", "--cases", folder, "--bmz", folder / "bmz.jsonl", "--oracle", "oracle")
                    results = svo.read_jsonl(folder / "results.jsonl")
                    self.assertEqual({r["status"] for r in results}, {status})


class MissingOutputTests(unittest.TestCase):
    def test_an_empty_export_of_hand_is_18_errors(self):
        with tempfile.TemporaryDirectory() as d:
            folder = Path(d)
            write_hand(folder)
            (folder / "bmz.jsonl").write_text("", encoding="utf-8")
            code, text = main_of(svo, "run", "--cases", folder, "--bmz", folder / "bmz.jsonl", "--oracle", "oracle")
            self.assertEqual(code, 1)
            self.assertIn('{"error": 18}', text)
            self.assertEqual(main_of(svo, "report", folder)[0], 1)

    def test_only_the_named_reasons_exclude_a_case(self):
        over = {"id": "case", "error": "chart_over_1_hour"}
        for case_row, bmz, status in (
                (row(), over, "excluded"), (row(), {"id": "case", "error": "boom"}, "error"), (row(), None, "error"),
                (row(excluded="no_notes"), None, "excluded"), (row(excluded="oracle_error: x"), None, "error")):
            with self.subTest(row=case_row["excluded"], bmz=bmz):
                result = judge(case_row, bmz, [], [])
                self.assertEqual(result["status"], status)
                self.assertTrue(result["reason"])

    def test_an_oracle_failure_is_an_error(self):
        for error in (RuntimeError("oracle exit 0xc0000374: "), fuzz.OracleHang("30 s"),
                      RuntimeError("oracle exit 0x2: openlr2_oracle: unknown directive")):
            with self.subTest(error=error):
                self.assertEqual(judge(row(mine_only_lanes="3"), export([]), [], error)["status"], "error")

    def test_duplicate_unknown_and_broken_lines_fail(self):
        with tempfile.TemporaryDirectory() as d:
            folder = Path(d)
            write_hand(folder)
            bmz = folder / "bmz.jsonl"
            args = ("run", "--cases", folder, "--bmz", bmz, "--oracle", "oracle")
            for text, message in (('{"id": "hand-00000"}\n' * 2, "duplicate id"), ('{"id": "other"}\n', "manifest"),
                                  ('{"id": "hand-00000"}\n{"id": \n', r"bmz\.jsonl:2: broken")):
                with self.subTest(message=message):
                    bmz.write_text(text, encoding="utf-8")
                    with self.assertRaisesRegex(SystemExit, message):
                        main_of(svo, *args)
            bmz.write_text("", encoding="utf-8")
            cases = (folder / "cases.jsonl").read_text(encoding="utf-8")
            (folder / "cases.jsonl").write_text(cases + '{"id": "other"}\n', encoding="utf-8")
            with self.assertRaisesRegex(SystemExit, "manifest"):
                main_of(svo, *args)
            (folder / "cases.jsonl").write_text(cases, encoding="utf-8")
            with (folder / "manifest.csv").open(encoding="utf-8", newline="") as handle:
                rows = list(csv.DictReader(handle))
            with (folder / "manifest.csv").open("a", encoding="utf-8", newline="") as handle:
                csv.DictWriter(handle, list(rows[0])).writerow(rows[0])
            with self.assertRaisesRegex(SystemExit, "duplicate id"):
                main_of(svo, *args)

    def test_a_load_difference_is_reported(self):
        case_row = row(set="B1", total_kind="absent", label="notes_1")
        dump = {"status": {"status": "dumped"}, "path": Path("dump.csv")}
        header = {"header": {}}
        with mock.patch.object(svo, "run_oracle", lambda *_: []), \
                mock.patch.object(svo, "oracle_view", lambda _: copy.deepcopy(header)), \
                mock.patch.object(svo, "bmz_view", lambda _: header), \
                mock.patch.object(svo, "compare", lambda *_: ["totalnotes 1 != 2"]):
            result = svo.judge_load(ARGS, case_row, {"chart": "chart.bms"}, dump)
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            passed = svo.report([result])
        self.assertFalse(passed)
        self.assertIn("totalnotes", out.getvalue())
        self.assertEqual(svo.judge_load(ARGS, case_row, {"chart": "chart.bms"},
                                        {"status": {"status": "error"}, "path": None})["status"], "error")


class FullComboGasTests(unittest.TestCase):
    def play(self, lamp: str, *, gauge: str = "Normal") -> dict:
        """C5 (Continue from Normal) with one GOOD: OpenLR2 cleared FULL COMBO, ended on EASY, GROOVE HP 70."""
        events = [[2010, 1, "good", 10]]
        lines = oracle_lines(events, notes=[(1, 2000, 0)], clear=5, hp=(70, 0, 0, 90), gauge=3)
        case_row = row(set="C5", gauge="Normal", gas="Continue", bottom="AssistEasy")
        return judge(case_row, export(events, clear=lamp, gauge=gauge), [(2010, 1)], lines)

    def test_a_lower_lamp_after_a_full_combo_is_not_the_gas_mode(self):
        result = self.play("Failed")
        self.assertEqual(result["status"], "diff", result["diffs"])
        self.assertIn("gas_lamp", item_names(result))

    def test_a_full_combo_lamp_is_equal(self):
        self.assertEqual(self.play("FullCombo")["status"], "equal")

    def test_the_result_gauge_is_compared_with_the_rule_gauge(self):
        for gauge, status in (("Normal", "equal"), ("Hard", "diff"), ("Hazard", "diff"), ("Easy", "diff")):
            with self.subTest(gauge=gauge):
                result = self.play("FullCombo", gauge=gauge)
                self.assertEqual(result["status"], status, result["diffs"])
                if status == "diff":
                    self.assertIn("gauge", item_names(result))


class GBattleTests(unittest.TestCase):
    def test_only_the_g_battle_play_sends_g_battle(self):
        events = [[2010, 1, "pgreat", 10]]
        lines = oracle_lines(events, notes=[(1, 2000, 0)])
        for own, solo, status in ((True, False, "equal"), (False, False, "diff"), (True, True, "diff"),
                                  (None, None, "diff")):
            with self.subTest(own=own, solo=solo):
                bmz, other = export(events), export(events)
                bmz["submission"]["play_options"]["g_battle"] = own
                other["submission"]["play_options"]["g_battle"] = solo
                result = judge(row(set="D"), bmz | {"solo": other, "arrange": "Normal"}, [(2010, 1)], lines)
                self.assertEqual(result["status"], status, result)
                if status == "diff":
                    self.assertEqual(item_names(result), ["g_battle"])


class ResultGaugeTests(unittest.TestCase):
    def pick(self, mode: str, start: str, bottom: str, *entries) -> str:
        bmz = gauges(*entries) | {"judge_events": [[2010, 1, "pgreat", 10]], "mine_hits": 0}
        return svo.gas_result_gauge(mode, start, bottom, bmz)

    def test_select_to_under_keeps_the_start_until_a_judgement_or_mine(self):
        for start in ("Normal", "Easy"):
            for events, mines, expected in (
                    ([], 0, start), ([], 1, "AssistEasy"), ([[100, 1, "empty_poor", -200]], 0, "AssistEasy")):
                with self.subTest(start=start, events=events, mines=mines):
                    bmz = gauges(("Hard", 100, True), ("Normal", 20, False), ("Easy", 20, False),
                                 ("AssistEasy", 20, False))
                    bmz.update(judge_events=events, mine_hits=mines)
                    self.assertEqual(svo.gas_result_gauge("SelectToUnder", start, "AssistEasy", bmz), expected)

    def test_continue_keeps_the_start_gauge(self):
        self.assertEqual(self.pick("Continue", "Hard", "AssistEasy", ("Hard", 0.0, False), ("Normal", 50.0, True)),
                         "Hard")

    def test_hard_to_groove_goes_to_normal_only_from_an_empty_hard_or_hazard(self):
        for start, value, expected in (("Hard", 0.0, "Normal"), ("Hard", 5.0, "Hard"), ("Hazard", 0.0, "Normal"),
                                       ("Easy", 0.0, "Easy")):
            with self.subTest(start=start, value=value):
                self.assertEqual(self.pick("HardToGroove", start, "AssistEasy", (start, value, False)), expected)

    def test_best_clear_takes_the_highest_qualified_gauge_at_or_above_the_low(self):
        for start, bottom, entries, expected in (
                ("Hard", "Easy", [("Hard", 50.0, False), ("Normal", 50.0, True), ("Easy", 50.0, True)], "Normal"),
                ("Hard", "Easy", [("Hard", 50.0, True), ("Normal", 50.0, True)], "Hard"),
                ("Hard", "Normal", [("Easy", 50.0, True)], "Normal"),
                ("Hard", "Normal", [("Hard", 50.0, False)], "Normal"),
                ("Easy", "Normal", [("Hard", 50.0, False)], "Easy"),
                ("Hazard", "AssistEasy", [("Hazard", 0.0, False)], "AssistEasy")):
            with self.subTest(start=start, bottom=bottom, entries=entries):
                self.assertEqual(self.pick("BestClear", start, bottom, *entries), expected)

    def test_select_to_under_does_not_take_a_qualified_gauge_above_the_start(self):
        for start, bottom, entries, expected in (
                ("Normal", "AssistEasy", [("Hard", 50.0, True), ("Easy", 50.0, True)], "Easy"),
                ("Normal", "Normal", [("Hard", 50.0, True)], "Normal"),
                ("Hard", "Normal", [("Hard", 50.0, False), ("Normal", 50.0, True)], "Normal"),
                ("Hard", "AssistEasy", [("Hard", 50.0, True), ("Easy", 50.0, True)], "Hard")):
            with self.subTest(start=start, bottom=bottom, entries=entries):
                self.assertEqual(self.pick("SelectToUnder", start, bottom, *entries), expected)

    def test_an_unknown_mode_is_a_value_error(self):
        with self.assertRaises(ValueError):
            self.pick("Bogus", "Normal", "AssistEasy")


class ParityShardTests(unittest.TestCase):
    def test_invalid_shard_or_count_is_refused_before_creating_output(self):
        with tempfile.TemporaryDirectory() as d:
            for option, value in (("--shard", -2), ("--count", -1), ("--count", 0)):
                with self.subTest(option=option, value=value), contextlib.redirect_stderr(io.StringIO()) as errors:
                    out = Path(d) / f"invalid{option}-{value}"
                    code, _ = exits(fuzz, "--parity", "B1", "--oracle", "oracle", "--output", out, option, value)
                    self.assertEqual(code, 2)
                    self.assertIn(f"error: {option}", errors.getvalue())
                    self.assertFalse(out.exists())

    def test_b1_shards_are_the_slices_of_the_whole_set(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            for shard in (0, 1):
                main_of(fuzz, "--parity", "B1", "--oracle", "oracle", "--output", root / f"s{shard}",
                        "--count", 200, "--shard", shard)
            main_of(fuzz, "--parity", "B1", "--oracle", "oracle", "--output", root / "whole", "--count", 400)
            first, second = manifest_rows(root / "s0"), manifest_rows(root / "s1")
            self.assertEqual((len(first), len(second)), (200, 124))
            self.assertFalse({r["id"] for r in first} & {r["id"] for r in second})
            self.assertEqual(first + second, manifest_rows(root / "whole"))
            self.assertEqual(case_files(root / "s0") | case_files(root / "s1"), case_files(root / "whole"))

    def test_a_hand_shard_continues_the_numbering(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            main_of(fuzz, "--parity", "hand", "--oracle", "oracle", "--output", root / "shard", "--count", 10,
                    "--shard", 1)
            main_of(fuzz, "--parity", "hand", "--oracle", "oracle", "--output", root / "whole")
            shard = root / "shard"
            self.assertEqual([r["id"] for r in manifest_rows(shard)], [f"hand-{i:05d}" for i in range(10, 18)])
            whole = case_files(root / "whole")
            self.assertEqual(case_files(shard), {name: whole[name] for name in case_files(shard)})

    def test_a_shard_outside_the_set_is_refused_before_its_folder_is_made(self):
        with tempfile.TemporaryDirectory() as d:
            out = Path(d) / "shard2"
            code, printed = exits(fuzz, "--parity", "B1", "--oracle", "oracle", "--output", out,
                                  "--count", 200, "--shard", 2)
            self.assertIsNotNone(code)
            self.assertEqual(printed, "")
            self.assertFalse(out.exists())


class ParityIdTests(unittest.TestCase):
    def test_the_first_case_of_each_b2_kind_has_its_own_id(self):
        notes = [(1, 2000.0, 2000.0, 0)]
        with tempfile.TemporaryDirectory() as d, mock.patch.object(fuzz, "arranged_notes", lambda *_: (notes, None)):
            out = Path(d)
            (out / "cases").mkdir()
            ids = []
            for kind in range(len(fuzz.B2_KINDS)):
                args = Namespace(seed=1, total_kind=kind, jobs=1, oracle="oracle", hang_timeout=1.0)
                row_of_case, _ = fuzz.parity_attempt(args, out, "B2", 0, 0)
                ids.append(row_of_case["id"])
        self.assertEqual(len(fuzz.B2_KINDS), 9)
        self.assertEqual(ids, [f"B2-1-{kind}-00000" for kind in range(9)])


class ChartHashTests(unittest.TestCase):
    def test_a_chart_that_is_not_the_one_played_is_an_error(self):
        other = export([])
        other["submission"]["chart"]["sha256"] = "ab" * 32
        other_solo = export([])
        other_solo["submission"]["chart"]["sha256"] = "cd" * 32
        lines = oracle_lines([], notes=[(1, 2000, 0)])
        for name, bmz, case_row, fill in (
                ("another chart", other, row(), True),
                ("no sha256", export([]), row(), False),
                ("solo of another chart", export([]) | {"solo": other_solo}, row(set="D"), True)):
            with self.subTest(name=name):
                result = judge(case_row, bmz, [], lines, fill_sha=fill)
                self.assertEqual(result["status"], "error")
                self.assertIn("sha256", result["reason"])


class ReportTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.folder = Path(tmp.name)
        write_hand(self.folder)

    def test_a_complete_set_of_equal_results_exits_0(self):
        write_results(self.folder, hand_results(self.folder))
        code, text = main_of(svo, "report", self.folder)
        self.assertEqual(code, 0)
        self.assertIn("hand", text)

    def test_results_that_do_not_match_the_manifest_are_refused_before_any_line(self):
        full = hand_results(self.folder)
        for name, items, pattern in (
                ("empty", [], "no result for 18 of 18"),
                ("one result", full[:1], "no result for 17 of 18"),
                ("same row twice", full[:1] * 2, "duplicate id"),
                ("unknown id", full[:17] + [full[17] | {"id": "other"}], "other"),
                ("unknown status", [item | {"status": "bogus"} if i == 0 else item for i, item in enumerate(full)],
                 None)):
            with self.subTest(name=name):
                write_results(self.folder, items)
                code, printed = exits(svo, "report", self.folder)
                self.assertIsNotNone(code)
                self.assertEqual(printed, "")
                if pattern:
                    self.assertRegex(str(code), pattern)

    def test_the_same_folder_twice_is_refused(self):
        write_results(self.folder, hand_results(self.folder))
        code, printed = exits(svo, "report", self.folder, self.folder)
        self.assertIsNotNone(code)
        self.assertEqual(printed, "")
        self.assertRegex(str(code), "duplicate")


class SinglePlayWith2pOption(unittest.TestCase):
    def test_only_2p_random_before_a_1p_s_random_is_refused(self):
        def bmz(refusal, sent="normal"):
            return {"refusal": refusal, "submission": {"play_options": {"arrange_2p": sent}}}

        refused = "LR2 rule single play with a 2P option is not sent"
        for arrange in fuzz.ARRANGE_NAMES:
            for arrange_2p in fuzz.ARRANGE_NAMES:
                expected = refused if (arrange, arrange_2p) == ("SRandom", "Random") else None
                self.assertIsNone(svo.check_single_2p(bmz(expected), arrange, arrange_2p))
        self.assertEqual(svo.check_single_2p(bmz(refused), "Random", "Mirror"), ("refusal", refused, None))
        self.assertEqual(svo.check_single_2p(bmz(None), "SRandom", "Random"), ("refusal", None, refused))
        self.assertEqual(svo.check_single_2p(bmz(None, "mirror"), "Random", "Mirror"),
                         ("sent_arrange_2p", "mirror", "normal"))


if __name__ == "__main__":
    unittest.main()
