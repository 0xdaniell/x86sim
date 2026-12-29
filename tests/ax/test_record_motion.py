import unittest

from record_motion import metrics, read_id


class Motion(unittest.TestCase):
    def test_repeat_skip_wrap_and_stall(self):
        m = metrics([0, .015, .030, .045, .125], [65534, 65535, 0, 0, 4])
        self.assertEqual((m["repeats"], m["skipped"], m["max_gap_ms"], m["updates_per_s"]), (1, 3, 80, 24))

    def test_static_and_invalid(self):
        self.assertIsNone(metrics([0], [0])["updates_per_s"])
        self.assertEqual(metrics([0, 1], [0, 0])["updates_per_s"], 0)
        for pts, ids in [([], []), ([0], []), ([0, 0], [1, 2]), ([0, 1], [3, 2])]:
            with self.assertRaises(ValueError):
                metrics(pts, ids)

    def test_strip(self):
        self.assertEqual(read_id(bytes([246, 7, 239, 14, 211] + [21] * 13)), 5)
        for row in (bytes(18), bytes([255, 0, 120] + [0] * 15)):
            with self.assertRaises(ValueError):
                read_id(row)


if __name__ == "__main__":
    unittest.main()
