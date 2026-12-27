"""Render the four monitor faces with the project's own GCC and LVGL in QEMU virt."""
import argparse
import concurrent.futures
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
LV = Path("managed_components/lvgl__lvgl")
UI = Path("main/ui")
FRAME_BYTES = 440 * 1920 * 3
FONTS = (14, 16, 20, 24, 28, 36, 48)


def sources(live=False):
    yield from UI.glob("face_*.c")
    yield UI / "ui_theme.c"
    yield UI / "ui_snapshot.c"
    yield UI / "mode_ai_beacon.c"
    yield UI / "mode_ai_stats.c"
    yield UI / "mode_audio.c"
    yield UI / "mode_gallery.c"
    yield UI / "scenes.c"
    yield UI / "motion.c"
    if live:
        yield UI / "ui_manager.c"
        yield UI / "swipe.c"
        yield Path("../simulator/board/live_devices.c")
        yield Path("../simulator/board/live.c")
    else:
        yield Path("main/core/ai_store.c")
        yield Path("tests/simulator/devices.c")
        yield Path("tests/test_runtime.c")
        yield Path("tests/render_swipe.c")
        yield Path("tests/render_faces.c")
    yield from (UI / "widgets").glob("*.c")
    yield from (UI / "fonts").glob("*.c")
    yield from map(Path, ("tests/virt_entry.S", "tests/virt_io.c"))
    for path in (LV / "src").rglob("*.c"):
        name = path.relative_to(LV / "src").as_posix()
        if name.startswith(("drivers/", "debugging/", "libs/", "others/")) and not name.startswith(
                ("libs/bin_decoder/", "libs/rle/", "libs/lz4/", "others/observer/", "others/snapshot/")):
            continue
        if name.startswith("font/") and "montserrat_" in name and path.stem.split("_")[-1] not in map(str, FONTS):
            continue
        if name.startswith("draw/") and "/" in name[5:] and not name.startswith(("draw/sw/", "draw/convert/", "draw/snapshot/")):
            continue
        yield path


def compile_fixture(temp, live=False):
    compiler = json.loads(Path("build/project_description.json").read_text(encoding="utf8"))["c_compiler"]
    cases = (ROOT.parent / "protocol/vectors.txt").read_text().splitlines()
    (temp / "vectors.h").write_text("".join(
        "static const uint8_t " + name + "[] = {" +
        ",".join(map(str, bytes.fromhex(blob))) + "};\n"
        for name, blob in (line.split() for line in cases)))
    flags = [compiler, f"-I{temp}", "-Itests/simulator", "-march=rv32imafc_zicsr_zifencei_zaamo_zalrsc", "-mabi=ilp32f", "-O2",
             "-std=gnu11", "-ffunction-sections", "-fdata-sections", "-Imain", "-Imain/ui", f"-I{LV}",
             "-DLV_CONF_SKIP", "-DLV_COLOR_DEPTH=24", "-DLV_DRAW_SW_CIRCLE_CACHE_SIZE=16",
             "-DLV_USE_STDLIB_MALLOC=LV_STDLIB_CLIB", "-DLV_USE_STDLIB_STRING=LV_STDLIB_CLIB",
             "-DLV_USE_STDLIB_SPRINTF=LV_STDLIB_CLIB", "-DLV_USE_LOG=0",
             *(f"-DLV_FONT_MONTSERRAT_{n}=1" for n in FONTS)]

    if live:
        flags[1:1] = ["-I../simulator/board", "-DMONOLITH_LIVE", "-DLV_USE_SNAPSHOT=1"]
    def compile_file(item):
        index, source = item
        obj = temp / f"{index}.o"
        extra = ["-I../simulator/board"] if source == Path("main/core/ai_store.c") else []
        subprocess.run([*flags, *extra, "-c", source, "-o", obj], check=True)
        return obj.as_posix()

    with concurrent.futures.ThreadPoolExecutor(max_workers=8) as pool:
        objects = list(pool.map(compile_file, enumerate(sorted(sources(live)))))
    rsp = temp / "objects.rsp"
    rsp.write_text("\n".join(f'"{obj}"' for obj in objects), encoding="utf8")
    elf = temp / "faces.elf"
    subprocess.run([*flags, "-nostdlib", "-Wl,--no-relax,--gc-sections", "-Ttests/virt.ld",
                    f"@{rsp}", "-Wl,--start-group", "-lc", "-lm", "-lgcc", "-Wl,--end-group",
                    "-o", elf], check=True)
    return elf


def render(temp, elf, sample_count):
    qemu = os.environ.get("QEMU_RISCV32") or shutil.which("qemu-system-riscv32") or r"D:\Tool\qemu\qemu-system-riscv32.exe"
    log = temp / "uart.log"
    dest = temp / "faces.raw"
    size = sample_count * FRAME_BYTES
    args = [qemu, "-M", "virt", "-m", "256M", "-bios", "none", "-kernel", elf,
            "-nographic", "-monitor", "stdio", "-serial", f"file:{log}"]
    with subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL) as proc:
        try:
            deadline = time.monotonic() + 60
            while not (log.exists() and log.read_bytes().endswith(b"!")):
                if log.exists() and log.read_bytes().endswith(b"#"):
                    raise RuntimeError(log.read_text().splitlines()[-1])
                if proc.poll() is not None or time.monotonic() > deadline:
                    raise RuntimeError("RISC-V renderer did not finish")
                time.sleep(0.1)
            # Keep the monitor open until the dump is complete. Windows stdio
            # monitors can drop the final quit command when a pipe hits EOF.
            proc.stdin.write(f'pmemsave 0x83000000 {size} "{dest.as_posix()}"\n'.encode())
            proc.stdin.flush()
            deadline = time.monotonic() + 30
            while not dest.exists() or dest.stat().st_size != size:
                if proc.poll() is not None or time.monotonic() > deadline:
                    raise RuntimeError("Incomplete RGB output")
                time.sleep(0.1)
            proc.stdin.write(b"quit\n")
            proc.stdin.flush()
            try:
                proc.wait(timeout=2)
            except subprocess.TimeoutExpired:
                proc.terminate()
        finally:
            if proc.poll() is None:
                proc.kill()
    if dest.stat().st_size != size:
        raise RuntimeError("Incomplete RGB output")
    return dest


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--export", type=Path, help="write actual LVGL scene frames as PPM")
    parser.add_argument("--save-raw", type=Path, help="save raw BGR888 frames (72 faces + 10 scenes) without overwriting existing files")
    args = parser.parse_args()
    output = args.export.resolve() if args.export else None
    raw_out = args.save_raw.resolve() if args.save_raw else None
    if raw_out and raw_out.exists():
        raise SystemExit(f"Refusing to overwrite existing raw evidence: {raw_out}")
    os.chdir(ROOT)
    expected = [line.split() for line in Path("tests/faces.sha256").read_text().splitlines()]
    with tempfile.TemporaryDirectory(dir="build", prefix="faces-") as work:
        temp = Path(work).relative_to(ROOT) if Path(work).is_absolute() else Path(work)
        frames = render(temp, compile_fixture(temp), len(expected) + 10)
        if raw_out:
            raw_out.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(frames, raw_out)
        with frames.open("rb") as f:
            changed = [name for digest, name in expected if hashlib.sha256(f.read(FRAME_BYTES)).hexdigest() != digest]
            if output:
                output.mkdir(parents=True, exist_ok=True)
            for theme in ("dark", "light"):
                scenes = set()
                for page in ("MON", "AUD", "GAL", "AI", "TKN"):
                    bgr = f.read(FRAME_BYTES)
                    scenes.add(hashlib.sha256(bgr).digest())
                    if output:
                        rgb = bytearray(bgr)
                        rgb[0::3], rgb[2::3] = bgr[2::3], bgr[0::3]
                        (output / f"{theme}-{page}.ppm").write_bytes(b"P6\\n440 1920\\n255\\n" + rgb)
                if len(scenes) != 5:
                    raise SystemExit(f"Scene selection failed in {theme}")
        if changed:
            raise SystemExit("Changed frames: " + ", ".join(changed))
        print(f"RGB888 verified: {len(expected)} frames + 10 scenes, swipe, motion, frame planner and B5 vectors")


if __name__ == "__main__":
    main()
