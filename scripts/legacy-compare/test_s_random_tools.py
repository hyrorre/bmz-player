"""The S-RANDOM options of the comparison tools: configuration parsing, the lane-order comparison
and the replay header the fuzz test writes."""

import struct
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from fuzz import replay_bytes  # noqa: E402
from loader_vs_oracle import compare_order, parse_config  # noqa: E402
from replay_to_oracle import oracle_input  # noqa: E402


class SRandomToolTests(unittest.TestCase):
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


if __name__ == "__main__":
    unittest.main()
