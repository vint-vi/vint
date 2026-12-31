"""Offline feasibility checks only. No HID, audio endpoint or game access.

Packet observations: https://github.com/boykopovar/AnyPS5/issues/2056
Windows reference: https://github.com/yyusvf/ds5-bt-haptics
"""
import math
import struct
import unittest
import zlib


def payload(first, second):
    """Two 256-frame stereo mixer calls. Box averaging is a test signal
    reducer, not a proposed production anti-alias filter."""
    if len(first) != 256 or len(second) != 256:
        raise ValueError("expected two complete mixer blocks")
    out = bytearray()
    for block in (first, second):
        for i in range(0, 256, 16):
            for channel in zip(*block[i:i + 16], strict=True):
                average = sum(x if math.isfinite(x) else 0 for x in channel) / 16
                out.append(max(-128, min(127, round(128 * average))) & 255)
    if len(out) != 64:
        raise ValueError("expected stereo")
    return out


def report(stereo, sequence, counter):
    if len(stereo) != 64:
        raise ValueError("expected 32 stereo samples")
    body = bytearray(138)
    body[:13] = bytes([0x32, (sequence & 15) << 4, 0x91, 7, 0xFE,
                       16, 16, 16, 16, 16, counter & 255, 0x92, 0x40])
    body[13:77] = stereo
    return body + struct.pack("<I", zlib.crc32(bytes([0xA2]) + body))


class WirelessHaptics(unittest.TestCase):
    def test_channel_order_clipping_and_nonfinite_input(self):
        out = payload([(2, -2)] * 256, [(math.nan, math.inf)] * 256)
        self.assertEqual(out, bytes([127, 128]) * 16 + bytes(32))
        self.assertEqual(payload([(1, -1), (-1, 1)] * 128, [(0, 0)] * 256), bytes(64))
        with self.assertRaises(ValueError):
            payload([], [(1, -1)] * 256)

    def test_wire_layout_and_crc_before_descriptor_padding(self):
        block = [(0.5, -0.5)] * 256
        packet = report(payload(block, block), 15, 255)
        self.assertEqual(len(packet), 142)
        self.assertEqual(packet[13:77], bytes([64, 192]) * 32)
        self.assertEqual(packet[77:138], bytes(61))
        self.assertEqual(packet[138:], bytes.fromhex("b0 b9 a0 fd"))

    def test_sample_clock_and_shared_sequence(self):
        # Interleave a light/trigger write every 7 packets, wrapping both
        # counters. Count source frames rather than rounding 10.667 ms to 11.
        block = [(0.5, -0.5)] * 256
        data = payload(block, block)
        sequence = sent = 0
        for i in range(3000):
            if i % 7 == 0:
                sequence += 1
            packet = report(data, sequence, i)
            self.assertEqual(packet[1], ((i + 1 + i // 7) % 16) * 16)
            self.assertEqual(packet[10], i % 256)
            sequence += 1
            sent += len(packet)
        self.assertEqual(sent, 426000)
        self.assertEqual(3000 * 512 / 48000, 3000 * 32 / 3000)
        self.assertEqual(3000 * 512 / 48000, 32)


if __name__ == "__main__":
    unittest.main()
