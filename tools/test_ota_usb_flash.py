"""Offline OTA regression tests. No hardware or serial handles are used."""
import contextlib
import io
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import ota_usb_flash as ota


class Port:
    def __init__(self, *chunks):
        self.chunks = list(chunks)

    def __enter__(self):
        return self

    def __exit__(self, *args):
        pass

    def reset_input_buffer(self):
        pass

    reset_output_buffer = flush = reset_input_buffer

    def write(self, data):
        return len(data)

    @property
    def in_waiting(self):
        return len(self.chunks[0])

    def read(self, n):
        chunk = self.chunks.pop(0)
        if len(chunk) > n:
            self.chunks.insert(0, chunk[n:])
        return chunk[:n]


class OtaTests(unittest.TestCase):
    def test_all_split_positions(self):
        legacy = b"$OTA_ACK,4096\r\n$OTA_OK,ota_1\n"
        binary = (ota.packet(ota.EVT_OTA_ACK, 1, b"\xff\x00\x10\x00\x00")
                  + ota.packet(ota.EVT_OTA_OK, 2, b"\x05ota_1"))
        for x5, wire in [(False, legacy), (True, binary)]:
            for i in range(len(wire) + 1):
                with self.subTest(x5=x5, split=i):
                    port = Port(wire[:i], wire[i:])
                    port._x5 = x5
                    for want in [("OTA_ACK", 4096), ("OTA_OK", "ota_1")]:
                        self.assertEqual(ota.read_ota_event(port, (want[0],), 1), want)

    def test_bad_crc_is_skipped_before_next_x5_ack(self):
        damaged = bytearray(ota.packet(ota.EVT_OTA_ACK, 1, b"\x011"))
        damaged[2] ^= 1
        port = Port(bytes(damaged) + ota.packet(ota.EVT_OTA_ACK, 2, b"\x042048"))
        port._x5 = True
        self.assertEqual(ota.read_ota_event(port, ("OTA_ACK",), 1), ("OTA_ACK", 2048))

    def simulate(self, pong, target="ota_1", ack=None):
        size = 4096
        first = Port(b"$PONG,case-subscreen,440x1920,v4.0,ota_0\n",
                     b"$OTA_READY,4096,ota_1\n",
                     f"$OTA_ACK,{ack or size}\n$OTA_OK,{target}\n".encode())
        log = io.StringIO()
        with patch.object(sys, "argv", ["ota", "-p", "mock", "-f", __file__]), \
                patch("builtins.open", return_value=io.BytesIO(bytes(size))), \
                patch.object(ota.serial, "Serial", side_effect=[first, Port(pong)]), \
                patch.object(ota.time, "sleep"), contextlib.redirect_stdout(log), \
                contextlib.redirect_stderr(log):
            code = ota.main()
        self.assertEqual("二次验槽通过" in log.getvalue(), code == 0)
        return code

    def test_boot_verification(self):
        for suffix, code in [(b"v4.0,ota_1,M2", 0), (b"v4.0,ota_0", 6),
                             (b"v1.1", 7), (b"v4.0,", 7)]:
            with self.subTest(suffix=suffix):
                self.assertEqual(self.simulate(b"$PONG,case-subscreen,440x1920," + suffix + b"\n"), code)
        self.assertEqual(self.simulate(b"$PONG,other,440x1920,v4.0,ota_1\n"), 7)

    def test_wrong_slot_and_ack(self):
        self.assertEqual(self.simulate(b"", target="ota_0"), 5)
        self.assertEqual(self.simulate(b"", target=""), 5)
        self.assertEqual(self.simulate(b"", ack=1), 4)

    def test_x5_binary_ota_end_to_end(self):
        size = 4096
        first = Port(
            b"$PONG,case-subscreen,440x1920,v5.1-abcdef,ota_0,B5,X5\n",
            ota.packet(ota.EVT_OTA_READY, 1, b"\xff\x00\x10\x00\x00\x05ota_1"),
            ota.packet(ota.EVT_OTA_ACK, 2, b"\xff\x00\x10\x00\x00")
            + ota.packet(ota.EVT_OTA_OK, 3, b"\x05ota_1"),
        )
        rebooted = Port(b"$PONG,case-subscreen,440x1920,v5.1-fedcba,ota_1,B5,X5\n")
        log = io.StringIO()
        with patch.object(sys, "argv", ["ota", "-p", "mock", "-f", __file__]), \
                patch("builtins.open", return_value=io.BytesIO(bytes(size))), \
                patch.object(ota.serial, "Serial", side_effect=[first, rebooted]), \
                patch.object(ota.time, "sleep"), contextlib.redirect_stdout(log), \
                contextlib.redirect_stderr(log):
            code = ota.main()
        self.assertEqual(code, 0)
        self.assertIn("二次验槽通过", log.getvalue())


if __name__ == "__main__":
    unittest.main()
