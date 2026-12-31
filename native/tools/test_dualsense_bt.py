"""Independent Windows Bluetooth wire vectors. No hardware or driver access.

Check the Rust encoder against zlib and the ds5-bt-haptics Windows bridge
(DS5BtHaptics/Protocol.cs and SelfTest.cs, upstream commit 3b07d4e).
"""
import struct
import unittest
import zlib


def packet(sequence, counter=0, data=b""):
    body = bytearray(138)
    body[:5] = bytes([0x32, (sequence & 15) << 4, 0x91, 1, 2])
    if data:
        if len(data) not in (64, 128):
            raise ValueError("expected one or two stereo frames")
        tag = 0x92 if len(data) == 64 else 0xD2
        body[3:10] = bytes([4, 0x66, 48, 48, counter & 255, tag, 64])
        body[10:10 + len(data)] = data
    return body + struct.pack("<I", zlib.crc32(bytes([0xA2]) + body))


class WirelessHaptics(unittest.TestCase):
    def test_start_and_single_frame(self):
        self.assertEqual(packet(0)[138:], bytes.fromhex("de 07 a7 49"))
        block = packet(15, 255, bytes([64, 192]) * 32)
        self.assertEqual(block[138:], bytes.fromhex("83 50 b0 73"))
        with self.assertRaises(ValueError):
            packet(0, 0, bytes(127))

    def test_bridge_double_frame_self_test(self):
        data = struct.pack("128b", *range(-64, 64))
        report = packet(0, 0, data)
        self.assertEqual(len(report), 142)
        self.assertEqual(report[138:], bytes.fromhex("fe dc 34 07"))
        self.assertEqual(packet(31, 254, bytes(range(128)))[138:], bytes.fromhex("3a 37 fe cc"))

    def test_audio_clock_and_shared_sequence(self):
        sequence = sent = 0
        for i in range(1500):
            if i % 7 == 0:
                sequence += 1  # interleaved light or trigger report
            report = packet(sequence, i * 2, bytes(128))
            self.assertEqual(report[1], ((i + 1 + i // 7) % 16) * 16)
            self.assertEqual(report[7], i * 2 % 256)
            sequence += 1
            sent += len(report)
        self.assertEqual(sent, 213000)
        self.assertEqual(1500 * 1024 / 48000, 1500 * 64 / 3000)
        self.assertEqual(1500 * 1024 / 48000, 32)


if __name__ == "__main__":
    unittest.main()
