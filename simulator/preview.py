"""Browse actual LVGL output from the RISC-V fixture without opening a COM port."""
import argparse
import math
from pathlib import Path
import subprocess
import sys
import tkinter as tk
from tkinter import ttk

ROOT = Path(__file__).resolve().parents[1]
OUTPUT = ROOT / "firmware/build/scenes"
PAGES = ("MON", "AUD", "GAL", "AI", "TKN")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--refresh", action="store_true", help="rebuild the QEMU scene fixture")
    args = parser.parse_args()
    paths = {(theme, index): OUTPUT / f"{theme}-{name}.ppm"
             for theme in ("light", "dark") for index, name in enumerate(PAGES)}
    if args.refresh or not all(p.is_file() for p in paths.values()):
        subprocess.run([sys.executable, "tools/check_ui_frames.py", "--export", str(OUTPUT)],
                       cwd=ROOT / "firmware", check=True)

    app = tk.Tk()
    app.title("Monolith · LVGL")
    app.configure(background="#161719")
    bar = ttk.Frame(app)
    bar.pack(fill="x")
    page = 0
    light = tk.BooleanVar()
    scale = math.ceil(1920 / max(1, app.winfo_screenheight() - 150))
    panel = tk.Label(app, borderwidth=0, highlightthickness=0)
    panel.pack()
    start = 0

    def show(index):
        nonlocal page
        page = index % len(PAGES)
        theme = "light" if light.get() else "dark"
        frame = tk.PhotoImage(file=str(paths[theme, page]))
        panel.image = frame.subsample(scale)
        panel.configure(image=panel.image)
        app.title(f"Monolith · {PAGES[page]} · {theme} · 1/{scale}")

    def press(event):
        nonlocal start
        start = event.x

    def release(event):
        if abs(event.x - start) > 20:
            show(page + (1 if event.x < start else -1))
        elif event.y * scale >= 1844:
            show(min(4, event.x * scale // 88))

    for n, name in enumerate(PAGES):
        ttk.Button(bar, text=name, width=5, command=lambda i=n: show(i)).pack(side="left")
    ttk.Checkbutton(bar, text="Light", variable=light, command=lambda: show(page)).pack(side="left")
    panel.bind("<ButtonPress-1>", press)
    panel.bind("<ButtonRelease-1>", release)
    app.bind("<Left>", lambda e: show(page - 1))
    app.bind("<Right>", lambda e: show(page + 1))
    show(0)
    app.mainloop()


if __name__ == "__main__":
    main()
