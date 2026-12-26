"""Interactive LVGL desktop. The guest never opens physical USB, NVS, player or OTA."""
import argparse
import json
import os
from pathlib import Path
import queue
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import tkinter as tk
from tkinter import ttk

SIM_DIR = Path(__file__).resolve().parent
PREFS_FILE = SIM_DIR / "live_prefs.json"
ROOT = SIM_DIR.parent / "firmware"
sys.path.insert(0, str(ROOT / "tools"))
from check_ui_frames import compile_fixture

DEFAULT_PREFS = {
    "mode": 0,
    "face": 0,
    "brightness": 90,
    "rotated": False,
    "light": False,
    "accent": 0xE52521,
    "cpu_alert": 82,
    "gpu_alert": 82,
}


def load_prefs() -> dict:
    prefs = dict(DEFAULT_PREFS)
    if PREFS_FILE.is_file():
        try:
            raw = json.loads(PREFS_FILE.read_text(encoding="utf8"))
            if isinstance(raw, dict):
                prefs["mode"] = int(raw.get("mode", 0)) % 5
                prefs["face"] = int(raw.get("face", 0)) % 4
                prefs["brightness"] = max(15, min(100, int(raw.get("brightness", 90))))
                prefs["rotated"] = bool(raw.get("rotated", False))
                prefs["light"] = bool(raw.get("light", False))
                prefs["accent"] = int(raw.get("accent", 0xE52521)) & 0xFFFFFF
                prefs["cpu_alert"] = max(60, min(100, int(raw.get("cpu_alert", 82))))
                prefs["gpu_alert"] = max(60, min(100, int(raw.get("gpu_alert", 82))))
        except Exception:
            pass
    return prefs


def save_prefs(prefs: dict) -> None:
    tmp = PREFS_FILE.with_suffix(".tmp")
    tmp.write_text(json.dumps(prefs, indent=2, ensure_ascii=False) + "\n", encoding="utf8")
    tmp.replace(PREFS_FILE)


def pack_prefs(prefs: dict) -> bytes:
    return struct.pack(
        "<BBBBBBBBI",
        int(prefs["mode"]) % 5,
        int(prefs["face"]) % 4,
        max(15, min(100, int(prefs["brightness"]))),
        1 if prefs["rotated"] else 0,
        1 if prefs["light"] else 0,
        max(60, min(100, int(prefs["cpu_alert"]))),
        max(60, min(100, int(prefs["gpu_alert"]))),
        0,
        int(prefs["accent"]) & 0xFFFFFF,
    )


def unpack_prefs(data: bytes) -> dict:
    mode, face, bl, rot, light, ca, ga, _, accent = struct.unpack("<BBBBBBBBI", data)
    return {
        "mode": mode if mode < 5 else 0,
        "face": face if face < 4 else 0,
        "brightness": bl if 15 <= bl <= 100 else 90,
        "rotated": bool(rot),
        "light": bool(light),
        "cpu_alert": ca if 60 <= ca <= 100 else 82,
        "gpu_alert": ga if 60 <= ga <= 100 else 82,
        "accent": accent & 0xFFFFFF,
    }


def recv_exact(sock: socket.socket, n: int) -> bytes:
    buf = bytearray()
    while len(buf) < n:
        chunk = sock.recv(n - len(buf))
        if not chunk:
            raise RuntimeError("模拟器串口已断开")
        buf.extend(chunk)
    return bytes(buf)


def read_frame_boundary(sock: socket.socket):
    """Consume framed ('E'/'P') records until '!' (dirty frame) or '.' (clean frame)."""
    events = []
    prefs_update = None
    while True:
        tag = recv_exact(sock, 1)
        if tag == b"!":
            return events, prefs_update, True
        if tag == b".":
            return events, prefs_update, False
        if tag in (b"E", b"P"):
            (length,) = struct.unpack("<H", recv_exact(sock, 2))
            payload = recv_exact(sock, length)
            if tag == b"E":
                events.append(payload.decode("utf-8", errors="replace"))
            elif length == 12:
                prefs_update = unpack_prefs(payload)
            continue
        raise RuntimeError(f"模拟器帧边界异常: 0x{tag[0]:02X}")


def qmp(proc, command, **args):
    msg = {"execute": command, "arguments": args}
    proc.stdin.write(json.dumps(msg).encode() + b"\n")
    proc.stdin.flush()
    while True:
        line = proc.stdout.readline()
        if not line:
            raise RuntimeError("QEMU 已退出")
        reply = json.loads(line)
        if "error" in reply:
            raise RuntimeError(reply["error"]["desc"])
        if "return" in reply:
            return reply["return"]


class Viewer:
    def __init__(self, root, elf):
        self.root = root
        self.elf = elf
        self.prefs = load_prefs()
        self.step = max(1, (1919 + root.winfo_screenheight() - 150) // max(1, root.winfo_screenheight() - 150))
        self.width = (439 + self.step) // self.step
        self.height = (1919 + self.step) // self.step
        self.commands = queue.SimpleQueue()
        self.frames = queue.Queue(1)
        self.ui_events = queue.SimpleQueue()
        self.stop = threading.Event()
        self.paused = threading.Event()
        self.light = tk.BooleanVar(value=self.prefs["light"])
        root.title("Monolith  /  LVGL")
        root.configure(background="#111114")
        self.panel = tk.Label(root, borderwidth=0, highlightthickness=0, background="#060607")
        self.panel.grid(row=0, column=0)
        self.image = tk.PhotoImage(width=self.width, height=self.height)
        self.panel.configure(image=self.image)
        bar = ttk.Frame(root, padding=12)
        bar.grid(row=0, column=1, sticky="ns")
        for i, label in enumerate(("MON", "AUD", "GAL", "AI", "TKN"), 1):
            ttk.Button(bar, text=f"{i}    {label}", command=lambda n=i: self.send(n)).pack(fill="x", pady=2)
            root.bind(str(i), lambda e, n=i: self.send(n))
        ttk.Separator(bar).pack(fill="x", pady=8)
        for i, label in enumerate(("Swiss", "Braun", "Matrix", "Avionics"), 6):
            ttk.Button(bar, text=label, command=lambda n=i: (self.send(1), self.send(n))).pack(fill="x", pady=2)
        ttk.Checkbutton(bar, text="浅色主题", variable=self.light,
                        command=lambda: self.send(10 + int(self.light.get()))).pack(pady=8)
        ttk.Separator(bar).pack(fill="x", pady=6)
        ttk.Button(bar, text="切换曲目 / 封面", command=lambda: self.send(12)).pack(fill="x", pady=2)
        ttk.Button(bar, text="清空音频封面", command=lambda: self.send(13)).pack(fill="x", pady=2)
        ttk.Button(bar, text="清空画廊", command=lambda: self.send(14)).pack(fill="x", pady=2)
        ttk.Button(bar, text="恢复画廊样例", command=lambda: self.send(15)).pack(fill="x", pady=2)
        ttk.Separator(bar).pack(fill="x", pady=6)
        ttk.Label(bar, text="设备动作与偏好日志").pack(anchor="w")
        self.log_box = tk.Text(bar, width=26, height=12, state="disabled",
                               background="#0B0B0D", foreground="#D4D4D8",
                               font=("Consolas", 8), borderwidth=1)
        self.log_box.pack(fill="both", expand=True, pady=(4, 6))
        self.status = ttk.Label(bar, text="正在连接 QEMU", wraplength=180)
        self.status.pack(side="bottom")
        self.panel.bind("<ButtonPress-1>", lambda e: self.touch(e, True))
        self.panel.bind("<B1-Motion>", lambda e: self.touch(e, True))
        self.panel.bind("<ButtonRelease-1>", lambda e: self.touch(e, False))
        root.bind("<Unmap>", lambda e: self.paused.set() if e.widget == root else None)
        root.bind("<Map>", lambda e: self.paused.clear() if e.widget == root else None)
        root.protocol("WM_DELETE_WINDOW", self.close)
        self.append_log(f"LOAD mode={self.prefs['mode']} face={self.prefs['face']} light={int(self.prefs['light'])}")
        self.worker = threading.Thread(target=self.run, daemon=True)
        self.worker.start()
        self.paint()

    def append_log(self, line: str):
        self.log_box.configure(state="normal")
        self.log_box.insert("end", line + "\n")
        lines = int(self.log_box.index("end-1c").split(".")[0])
        if lines > 80:
            self.log_box.delete("1.0", f"{lines - 80}.0")
        self.log_box.see("end")
        self.log_box.configure(state="disabled")

    def send(self, code):
        self.commands.put((code, None))

    def touch(self, event, pressed):
        self.commands.put((0, (pressed, min(439, max(0, event.x * self.step)),
                               min(1919, max(0, event.y * self.step)))))

    def close(self):
        self.stop.set()
        self.root.destroy()

    def paint(self):
        while not self.ui_events.empty():
            kind, value = self.ui_events.get_nowait()
            if kind == "log":
                self.append_log(value)
            elif kind == "light":
                if self.light.get() != value:
                    self.light.set(value)
        try:
            data = self.frames.get_nowait()
            if isinstance(data, str):
                self.status.configure(text=data)
                return
            self.image.configure(data=data, format="PPM")
            self.status.configure(text="鼠标点击或滑动 · 数字键 1–5 切页")
        except queue.Empty:
            pass
        self.root.after(16, self.paint)

    def run(self):
        try:
            with tempfile.TemporaryDirectory(dir="build") as tmp, socket.socket() as listener:
                listener.bind(("127.0.0.1", 0))
                listener.listen(1)
                listener.settimeout(8)
                qemu = os.getenv("QEMU_RISCV32") or shutil.which("qemu-system-riscv32") or r"D:\Tool\qemu\qemu-system-riscv32.exe"
                cmd = [qemu, "-M", "virt", "-m", "256M", "-bios", "none", "-kernel", self.elf,
                       "-display", "none", "-qmp", "stdio", "-serial", f"tcp:127.0.0.1:{listener.getsockname()[1]}"]
                with subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as proc:
                    try:
                        qmp(proc, "qmp_capabilities")
                        with listener.accept()[0] as uart:
                            uart.settimeout(8)
                            self.loop(proc, uart, Path(tmp).resolve() / "frame.rgb")
                    finally:
                        if proc.poll() is None:
                            proc.kill()
        except Exception as exc:
            if not self.stop.is_set():
                self.frames.put(str(exc))

    def _consume_guest_records(self, events, prefs_update):
        for ev in events:
            self.ui_events.put(("log", ev))
        if prefs_update is not None:
            self.prefs = prefs_update
            try:
                save_prefs(prefs_update)
            except Exception as exc:
                self.ui_events.put(("log", f"PREFS ERR {exc}"))
            else:
                self.ui_events.put(("light", prefs_update["light"]))
                self.ui_events.put((
                    "log",
                    f"PREFS mode={prefs_update['mode']} face={prefs_update['face']} "
                    f"bl={prefs_update['brightness']} light={int(prefs_update['light'])}",
                ))

    def loop(self, proc, uart, path):
        pointer = (False, 0, 0)
        size = self.width * self.height * 3
        header = f"P6\n{self.width} {self.height}\n255\n".encode()
        last = time.monotonic()
        if recv_exact(uart, 1) != b"?":
            raise RuntimeError("模拟器启动握手失败")
        uart.sendall(pack_prefs(self.prefs))
        events, prefs_update, _ = read_frame_boundary(uart)
        self._consume_guest_records(events, prefs_update)
        qmp(proc, "stop")
        while not self.stop.is_set():
            if self.paused.is_set():
                while self.paused.is_set() and not self.stop.wait(0.1):
                    pass
            now = time.monotonic()
            if self.stop.wait(max(0., 1 / 30 - (now - last))):
                return
            now = time.monotonic()
            dt = min(200, max(1, round((now - last) * 1000)))
            last = now
            code = 0
            # Preserve press/release edges even if the guest falls behind the mouse.
            while not self.commands.empty():
                code, event = self.commands.get()
                if event is None:
                    break
                edge = pointer[0] != event[0]
                pointer = event
                if edge:
                    break
            qmp(proc, "cont")
            uart.sendall(struct.pack("<BBBBHH", code, dt, self.step, *pointer))
            events, prefs_update, dirty = read_frame_boundary(uart)
            self._consume_guest_records(events, prefs_update)
            qmp(proc, "stop")
            if dirty:
                qmp(proc, "pmemsave", val=0x83000000, size=size, filename=path.as_posix())
                pixels = path.read_bytes()
                if len(pixels) != size:
                    raise RuntimeError("模拟器画面不完整")
                if not self.frames.full():
                    self.frames.put_nowait(header + pixels)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--build-only", action="store_true")
    parser.add_argument("--reuse", action="store_true", help="reuse the last live guest build")
    args = parser.parse_args()
    os.chdir(ROOT)
    work = Path("build/live")
    work.mkdir(parents=True, exist_ok=True)
    elf = work / "faces.elf"
    if not args.reuse or not elf.exists():
        elf = compile_fixture(work, live=True)
    if not args.build_only:
        root = tk.Tk()
        viewer = Viewer(root, elf)
        root.mainloop()
        viewer.stop.set()
        viewer.worker.join(timeout=10)


if __name__ == "__main__":
    main()
