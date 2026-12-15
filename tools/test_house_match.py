import unittest
from house_walk import Pose, LIVING, FRONT, CENTER
from house_match import segments, matched, EDGES


def track():
    road = [(100+i, LIVING-i*(LIVING-FRONT)/8) for i in range(9)]
    road += [(108+i, FRONT+i*(LIVING-FRONT)/8) for i in range(1,9)]
    return [Pose(100 + (t-100)/1.15, i, CENTER, y, 7., 180 if t<=108 else 0)
            for i,(t,y) in enumerate(road)]


class MatchTests(unittest.TestCase):
    def test_two_directions_and_interpolation(self):
        # Subdivide to the tracker's 10 Hz cadence.
        ps = dense_track()
        cuts = segments(ps)
        self.assertEqual(len(cuts), 8)
        lo = 100 + (LIVING-EDGES[0]) / (LIVING-FRONT) * 8/1.15
        self.assertEqual(cuts[0][0], round(lo*1e6))
        self.assertLess(cuts[3][1], cuts[4][0])
        self.assertEqual(cuts[2][1], cuts[3][0])
        self.assertLess(cuts[7][1], round(ps[-1].unix_s*1e6))

    def test_recorder_gaps_rejected(self):
        ps = dense_track()
        with self.assertRaises(ValueError):
            segments(ps[:10]+ps[50:])

    def test_shared_endpoints_once_and_no_turn(self):
        ps = dense_track()
        a = segments(ps)[0][0]
        records = [(t, 25000) for t in range(a-50000, 114000000, 25000)]
        result = matched(ps, records)
        bins = result["sections"]
        self.assertEqual(result["presents"], sum(b["presents"] for b in bins))
        self.assertEqual(result["frame_ms"],25.)
        self.assertEqual(result["fps"],40.)
        self.assertEqual(len(bins),8)
        self.assertEqual(result["presents"],sum(any(lo<t<=hi for lo,hi in segments(ps)) for t,d in records))

    def test_missing_middle_data_fails_closed(self):
        ps = dense_track()
        with self.assertRaises(ValueError):
            matched(ps, [(t,25000) for t in range(100000000,114000000,25000) if not 103000000<t<104000000])


def dense_track():
    pts = track()
    dense = []
    for a,b in zip(pts,pts[1:]):
        for j in range(10):
            dense.append(Pose(a.unix_s+(b.unix_s-a.unix_s)*j/10,
                              len(dense),CENTER,a.y+(b.y-a.y)*j/10,7.,a.heading))
    dense.append(pts[-1]._replace(frame=len(dense)))
    return dense
