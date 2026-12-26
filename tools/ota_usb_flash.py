# -*- coding: utf-8 -*-
"""
Monolith v5 免拔线高速 USB-CDC OTA 升级工具。
直接通过丝印 "USB" 口（TinyUSB CDC，VID 0x303A / PID 0x4021）写入另一 OTA 分区并校验 SHA-256，
完成后自动切换启动槽位并重启（若新固件异常，Bootloader 自动回滚到旧槽位）。
兼容旧版 v4 文本协议 ($OTA_BEGIN) 与新版 v5 纯二进制协议 (X5 CMD_OTA_BEGIN)。
"""
import argparse
import hashlib
import os
import struct
import sys
import time
import zlib

try:
    import serial
except ImportError:  # 允许无 pyserial 环境直接运行离线协议单元测试
    class _MissingSerialModule:
        @staticmethod
        def Serial(*_args, **_kwargs):
            raise RuntimeError("未安装 pyserial，请先执行: pip install pyserial")

    serial = _MissingSerialModule()
try:
    from .wire_ids import (
        VERSION,
        CMD_OTA_BEGIN,
        EVT_OTA_READY,
        EVT_OTA_ACK,
        EVT_OTA_OK,
        EVT_OTA_ERR,
        STREAM_OTA_DATA,
    )
except ImportError:
    from wire_ids import (
        VERSION,
        CMD_OTA_BEGIN,
        EVT_OTA_READY,
        EVT_OTA_ACK,
        EVT_OTA_OK,
        EVT_OTA_ERR,
        STREAM_OTA_DATA,
    )


def packet(op, seq, payload):
    raw = struct.pack("<2sBBHHII", b"MO", VERSION, *op, 0, seq, len(payload)) + payload
    raw += struct.pack("<I", zlib.crc32(raw))
    return b"\xfe" + raw.replace(b"\xfd", b"\xfd\xdd").replace(
        b"\xfe", b"\xfd\xde").replace(b"\xff", b"\xfd\xdf") + b"\xff"


def _read_u32_field(payload: bytes, pos: int):
    if pos >= len(payload):
        return None, pos
    tag = payload[pos]
    pos += 1
    if tag == 255:
        if pos + 4 > len(payload):
            return None, pos
        return int.from_bytes(payload[pos:pos + 4], "little"), pos + 4
    if pos + tag > len(payload):
        return None, pos
    text = payload[pos:pos + tag].decode("ascii", errors="strict")
    if not text.isdigit():
        return None, pos
    return int(text), pos + tag


def _read_str_field(payload: bytes, pos: int):
    if pos >= len(payload):
        return None, pos
    tag = payload[pos]
    pos += 1
    if tag == 255:
        if pos + 4 > len(payload):
            return None, pos
        return str(int.from_bytes(payload[pos:pos + 4], "little")), pos + 4
    if pos + tag > len(payload):
        return None, pos
    return payload[pos:pos + tag].decode("ascii", errors="strict"), pos + tag


def decode_x5_ota_event(encoded: bytes):
    raw = bytearray()
    escape = False
    for byte in encoded:
        if escape:
            if byte not in (221, 222, 223):
                return None
            raw.append(byte ^ 32)
            escape = False
        elif byte == 253:
            escape = True
        else:
            raw.append(byte)
    if escape or len(raw) < 20 or zlib.crc32(raw[:-4]) != int.from_bytes(raw[-4:], "little"):
        return None
    magic, version, ch, kind, flags, _, size = struct.unpack_from("<2sBBHHII", raw)
    if (magic, version, flags, size) != (b"MO", VERSION, 0, len(raw) - 20):
        return None
    payload = bytes(raw[16:-4])
    op = (ch, kind)
    try:
        if op == EVT_OTA_READY:
            chunk_size, pos = _read_u32_field(payload, 0)
            slot, pos = _read_str_field(payload, pos)
            if chunk_size is not None and slot is not None and pos == len(payload):
                return ("OTA_READY", chunk_size, slot)
        elif op == EVT_OTA_ACK:
            offset, pos = _read_u32_field(payload, 0)
            if offset is not None and pos == len(payload):
                return ("OTA_ACK", offset)
        elif op == EVT_OTA_OK:
            slot, pos = _read_str_field(payload, 0)
            if slot is not None and pos == len(payload):
                return ("OTA_OK", slot)
        elif op == EVT_OTA_ERR:
            reason, pos = _read_str_field(payload, 0)
            if reason is not None and pos == len(payload):
                return ("OTA_ERR", reason)
    except UnicodeDecodeError:
        return None
    return None


def parse_legacy_ota_line(line: str):
    if line.startswith("$OTA_READY,"):
        parts = line.split(",")
        if len(parts) == 3 and parts[1].isascii() and parts[1].isdigit():
            return ("OTA_READY", int(parts[1]), parts[2])
    elif line.startswith("$OTA_ACK,"):
        parts = line.split(",")
        if len(parts) == 2 and parts[1].isascii() and parts[1].isdigit():
            return ("OTA_ACK", int(parts[1]))
    elif line.startswith("$OTA_OK,"):
        parts = line.split(",")
        if len(parts) == 2:
            return ("OTA_OK", parts[1])
    elif line.startswith("$OTA_ERR,"):
        return ("OTA_ERR", line[len("$OTA_ERR,"):])
    return None


def xor_frame(body: str) -> bytes:
    x = 0
    for b in body.encode("ascii"):
        x ^= b
    return f"${body}*{x:02X}\n".encode("ascii")


def read_pong_line(ser, timeout_s: float) -> str:
    deadline = time.monotonic() + timeout_s
    buf = getattr(ser, "_monolith_rx", None)
    if buf is None:
        ser._monolith_rx = buf = bytearray()
    while time.monotonic() < deadline:
        while b"\n" in buf:
            idx = buf.index(b"\n")
            line = buf[:idx].decode("utf-8", errors="replace").strip()
            del buf[: idx + 1]
            if line.startswith("$PONG,"):
                return line
        if len(buf) > 1024:
            raise ValueError("串口应答过长")
        buf.extend(ser.read(min(ser.in_waiting or 1, 1024)))
    raise TimeoutError(f"等待设备应答 $PONG 超时 ({timeout_s:.1f}s)")


def read_ota_event(ser, kinds: tuple[str, ...], timeout_s: float):
    deadline = time.monotonic() + timeout_s
    buf = getattr(ser, "_monolith_rx", None)
    if buf is None:
        ser._monolith_rx = buf = bytearray()
    while time.monotonic() < deadline:
        if getattr(ser, "_x5", False):
            while 255 in buf:
                end = buf.index(255)
                start = buf.rfind(b"\xfe", 0, end)
                ev = decode_x5_ota_event(bytes(buf[start + 1:end])) if start >= 0 else None
                del buf[: end + 1]
                if ev is not None and ev[0] in kinds:
                    return ev
            if len(buf) > 2200:
                raise ValueError("X5 应答过长")
            buf.extend(ser.read(min(ser.in_waiting or 1, 1024)))
            continue
        while b"\n" in buf:
            idx = buf.index(b"\n")
            line = buf[:idx].decode("utf-8", errors="replace").strip()
            del buf[: idx + 1]
            ev = parse_legacy_ota_line(line)
            if ev is not None and ev[0] in kinds:
                return ev
        if len(buf) > 1024:
            raise ValueError("串口应答过长")
        buf.extend(ser.read(min(ser.in_waiting or 1, 1024)))
    raise TimeoutError(f"等待设备应答 {kinds} 超时 ({timeout_s:.1f}s)")


def _candidate_verify_ports(primary: str) -> list[str]:
    ports = [primary]
    try:
        from serial.tools import list_ports

        for info in list_ports.comports():
            if (
                getattr(info, "vid", None) == 0x303A
                and getattr(info, "pid", None) in (0x4001, 0x4021)
                and info.device not in ports
            ):
                ports.append(info.device)
    except Exception:
        pass
    return ports


SLOTS = ("ota_0", "ota_1")


def check_pong(line: str) -> list[str]:
    fields = [v.strip() for v in line.split(",")]
    if len(fields) < 4 or fields[:3] != ["$PONG", "case-subscreen", "440x1920"] or not fields[3]:
        raise ValueError("设备标识或版本无效")
    return fields


def main() -> int:
    ap = argparse.ArgumentParser(description="CaseSubscreen USB-CDC High-Speed OTA Flasher")
    ap.add_argument("-p", "--port", required=True, help="目标串口，例如 COM4（右侧 USB 口）")
    ap.add_argument("-f", "--firmware", required=True, help="固件 bin 路径，例如 case_subscreen_monitor.bin")
    args = ap.parse_args()

    if not os.path.isfile(args.firmware):
        print(f"[ERROR] 固件文件不存在: {args.firmware}", file=sys.stderr)
        return 1

    with open(args.firmware, "rb") as fp:
        data = fp.read()
    total = len(data)
    sha_hex = hashlib.sha256(data).hexdigest().upper()

    print(f"=== CaseSubscreen USB-CDC High-Speed OTA ({args.port}) ===")
    print(f"  固件 : {args.firmware}")
    print(f"  大小 : {total:,} bytes ({total / 1024.0:.1f} KiB)")
    print(f"  SHA  : {sha_hex}")

    with serial.Serial(args.port, 115200, timeout=0.2, write_timeout=5.0) as ser:
        ser.reset_input_buffer()
        ser.reset_output_buffer()

        # 1. 握手确认设备支持 USB OTA 与能力位
        ser.write(b"$PING\n")
        ser.flush()
        pong = read_pong_line(ser, 3.0)
        try:
            initial = check_pong(pong)
        except ValueError as exc:
            print(f"[ERROR] 握手失败。{exc}", file=sys.stderr)
            return 2
        print(f"  设备 : {pong}")

        # 2. 启动 OTA 会话
        ser._x5 = "X5" in initial[5:]
        if ser._x5:
            ser.write(packet(CMD_OTA_BEGIN, 1, struct.pack("<BIB", 255, total, 64) + sha_hex.encode("ascii")))
        else:
            ser.write(xor_frame(f"OTA_BEGIN,{total},{sha_hex}"))
        ser.flush()
        resp = read_ota_event(ser, ("OTA_READY", "OTA_ERR"), 8.0)
        if resp[0] == "OTA_ERR":
            print(f"[ERROR] 设备拒绝 OTA: {resp[1]}", file=sys.stderr)
            return 2

        chunk_size, target_slot = resp[1], resp[2]
        if not 0 < chunk_size <= 4096 or target_slot not in SLOTS:
            print(f"[ERROR] 无效的 OTA_READY {resp}", file=sys.stderr)
            return 2
        if len(initial) > 4 and initial[4] == target_slot:
            print("[ERROR] 目标与正在运行的槽位相同", file=sys.stderr)
            return 2
        print(f"  目标 : 分区 {target_slot}（流控块大小 {chunk_size} B）")

        # 3. 逐块高速发送 + 严格流控 ACK
        t0 = time.monotonic()
        sent = 0
        last_print = -1
        while sent < total:
            end = min(sent + chunk_size, total)
            if ser._x5:
                for offset in range(sent, end, 1024):
                    ser.write(packet(STREAM_OTA_DATA, offset, data[offset:min(offset + 1024, end)]))
            else:
                ser.write(data[sent:end])
            ser.flush()
            ack = read_ota_event(ser, ("OTA_ACK", "OTA_ERR"), 10.0)
            if ack[0] == "OTA_ERR":
                print(f"\n[ERROR] 写入失败: {ack[1]}", file=sys.stderr)
                return 3
            if ack[1] != end:
                print(f"\n[ERROR] 偏移不一致: 期望 {end}, 设备回报 {ack[1]}", file=sys.stderr)
                return 4
            sent = end
            pct = int(sent * 100 // total)
            if pct != last_print and (pct % 5 == 0 or pct == 100):
                last_print = pct
                elapsed = max(time.monotonic() - t0, 0.001)
                kbps = (sent / 1024.0) / elapsed
                bar = "=" * (pct // 5) + " " * (20 - pct // 5)
                print(f"\r  [{bar}] {pct:3d}%  {sent / 1024.0:6.1f}/{total / 1024.0:.1f} KiB  ({kbps:.0f} KiB/s)", end="", flush=True)

        # 4. 等待设备完成硬件 SHA-256 校验与切换启动分区
        final = read_ota_event(ser, ("OTA_OK", "OTA_ERR"), 10.0)
        print()
        if final[0] == "OTA_ERR":
            print(f"[ERROR] 最终校验失败: {final[1]}", file=sys.stderr)
            return 5

        dt = time.monotonic() - t0
        if final[1] != target_slot:
            print(f"[ERROR] 写入槽位与预期不一致 {final[1]}", file=sys.stderr)
            return 5
        confirmed_slot = target_slot
        print(f"  镜像已写入 {confirmed_slot}（用时 {dt:.2f}s），等待设备优雅重启并二次验槽...")

    # 5. 重启后自动重连串口发 $PING 复核实际运行槽位，防止静默回滚（兼容 PID 变更导致的 COM 号切换）
    time.sleep(1.8)
    verify_deadline = time.monotonic() + 14.0
    reconnected_pong = None
    verified_port = args.port
    while time.monotonic() < verify_deadline and not reconnected_pong:
        for candidate in _candidate_verify_ports(args.port):
            try:
                with serial.Serial(candidate, 115200, timeout=0.25, write_timeout=1.0) as ser:
                    ser.reset_input_buffer()
                    ser.write(b"$PING\n")
                    ser.flush()
                    reconnected_pong = read_pong_line(ser, 1.5)
                    verified_port = candidate
                    break
            except Exception:
                continue
        if not reconnected_pong:
            time.sleep(0.4)

    if not reconnected_pong:
        print(
            f"[WARN] 14s 内未在 {args.port} 收到重启后的 $PONG（可能串口号变化或尚未枚举完成），请在控制中心核对运行槽位。",
            file=sys.stderr,
        )
        return 7

    try:
        p_parts = check_pong(reconnected_pong)
        if len(p_parts) < 5 or p_parts[4] not in SLOTS:
            raise ValueError("缺少有效运行槽位")
    except ValueError as exc:
        print(f"[ERROR] 写入完成，启动未确认。{exc}", file=sys.stderr)
        return 7
    booted_ver, booted_slot = p_parts[3:5]
    if booted_slot != confirmed_slot:
        print(
            f"[ERROR] 检测到 Bootloader 自动回滚！目标槽位 {confirmed_slot}，但重启后仍运行在 {booted_slot} ({booted_ver})！",
            file=sys.stderr,
        )
        return 6

    print(f"✅ USB OTA 升级并二次验槽通过！当前运行 ({verified_port}): {booted_ver} · {booted_slot}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
