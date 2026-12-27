"""The S-RANDOM options of the comparison tools: configuration parsing, the lane-order comparison
and the replay header the fuzz test writes."""

import sqlite3
import struct
import tempfile
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from fuzz import dp_matrix, lr2_scan_keymode, replay_bytes, run_runner, standard_pms_channel  # noqa: E402
from loader_vs_oracle import compare_order, parse_config  # noqa: E402
from oracle_vs_bmz import keymodes  # noqa: E402
from replay_to_oracle import oracle_input  # noqa: E402


class SRandomToolTests(unittest.TestCase):
    def test_an_empty_worker_chunk_does_not_launch_the_runner(self):
        self.assertEqual(run_runner("does-not-exist", []), [])

    def test_matching_hashes_keep_the_mode_of_the_selected_path(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d).resolve()
            folder = root / "LR2files/Database"
            folder.mkdir(parents=True)
            db = sqlite3.connect(folder / "song.db")
            with db:
                db.execute("CREATE TABLE song(hash TEXT, path TEXT, mode INTEGER)")
                db.executemany("INSERT INTO song VALUES('aa', ?, ?)", [("a.bms", 5), ("a.pms", 9)])
            db.close()
            modes = keymodes(root)
            self.assertEqual(modes["aa", root / "a.bms"], 5)
            self.assertEqual(modes["aa", root / "a.pms"], 9)

    def test_standard_pms_rewrites_all_four_channel_groups(self):
        for before, after in [("18", "22"), ("39", "43"), ("56", "64"), ("D7", "E5"),
                              ("11", "11"), ("08", "08"), ("01", "01")]:
            self.assertEqual(standard_pms_channel(f"#001{before}:0001"), f"#001{after}:0001")
        self.assertEqual(standard_pms_channel("#IF 1"), "#IF 1")

    def test_pms_edges_exclude_scratches_and_dp_inputs(self):
        data = replay_bytes([(100, lane, 1) for lane in [0, 8, 9, 10, 11]], 0, 1, 0, 0, 0, 0, 0)
        lines = oracle_input("test.pms", data, 9).splitlines()
        self.assertEqual([line for line in lines if line.startswith("e ")], ["e 100 8 1", "e 100 9 1"])
        self.assertEqual(lr2_scan_keymode(b"#00122:01", pms=True), 9)
        self.assertEqual(lr2_scan_keymode(b"#FP/DSC\n#00129:01"), 9)
        self.assertEqual(lr2_scan_keymode(b"#IF 2\n#FP/DSC\n#ENDIF\n#00129:01"), 14)

    def test_a_config_is_filled_up_to_five_values(self):
        self.assertEqual(parse_config("3,0"), (3, 0, 0, 0, 0))
        self.assertEqual(parse_config("3,3,1,1,1"), (3, 3, 1, 1, 1))

    def test_a_lane_in_another_order_or_with_another_exact_time_differs(self):
        oracle = {"ordered": {1: [(100, -1, -1), (200, -1, -1)]}, "exact": {1: [0.1, 0.2]}}
        same = {"ordered": {1: [(100, -1, -1), (200, -1, -1)]}, "exact": {1: [0.1, 0.2]}}
        self.assertEqual(compare_order(oracle, same), [])
        reordered = {"ordered": {1: [(200, -1, -1), (100, -1, -1)]}, "exact": {1: [0.2, 0.1]}}
        self.assertTrue(compare_order(oracle, reordered))
        other_time = {"ordered": {1: [(100, -1, -1), (200, -1, -1)]}, "exact": {1: [0.1, 0.2000001]}}
        self.assertTrue(compare_order(oracle, other_time))

    def test_the_fuzz_replay_carries_both_sides_and_the_scratch_options(self):
        data = replay_bytes([(10, 1, 1)], 3, 7, 0, 0, arrange_2p=2, randsc=1, randsc_2p=0)
        rows = [struct.unpack_from("<iB3xi", data, i) for i in range(0, len(data), 12)]
        header = {op: value for ms, op, value in rows if ms == 0}
        self.assertEqual((header[103], header[153], header[106], header[156]), (3, 2, 1, 0))
        text = oracle_input("chart.bms", data, 14)
        self.assertIn("random 3 2", text)
        self.assertIn("randsc 1 0", text)
        self.assertIn("dpflip 0", text)

    def test_dp_matrix_covers_all_arrangements_with_and_without_flip(self):
        cases = list(dp_matrix([1, 391]))
        self.assertEqual(len(cases), 200)
        self.assertEqual(sum(c["s_random"] for c in cases), 128)
        self.assertEqual(len({tuple(c.items()) for c in cases}), 200)
        for c in cases:
            replay = replay_bytes([(10, 10, 1), (11, 15, 1)], c["arrange"], c["lr2_seed"], 0, 0,
                                  c["arrange_2p"], c["randsc"], c["randsc_2p"], c["dpflip"])
            text = oracle_input("chart.bms", replay, c["keymode"]).splitlines()
            self.assertIn(f"dpflip {c['dpflip']}", text)
            self.assertIn(f"seed {c['lr2_seed']}", text)
            self.assertIn(f"random {c['arrange']} {c['arrange_2p']}", text)
            self.assertIn(f"randsc {c['randsc']} {c['randsc_2p']}", text)
            self.assertEqual(text[-2:], ["e 10 10 1", "e 11 15 1"])


if __name__ == "__main__":
    unittest.main()
