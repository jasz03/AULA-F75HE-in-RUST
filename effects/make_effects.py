"""Make looping test animations for the AULA F75 HE as GIFs that the app can open.

Needs Pillow. This only writes GIF files, it never talks to the keyboard.
Usage: make_effects.py [name ...]   (no names: make all of them)

An effect is a function (x, y, t) -> (red, green, blue), each from 0 to 1.
x and y are the center of a key in key units, and t runs from 0 to 1 over the loop.
To loop without a jump, an effect must look the same at t = 0 and t = 1.
"""
import math
import random
import re
import sys
from colorsys import hsv_to_rgb
from pathlib import Path

from PIL import Image, ImageDraw

HERE = Path(__file__).resolve().parent
LAYOUT = HERE.parent / "protocol" / "src" / "layout.rs"
WIDTH, HEIGHT = 16.0, 6.15
PICTURE = (320, 123)
DELAY_MS = 70  # The app shows no frame for less than this.
TAU = math.tau


def read_keys():
    """Reads (x, y, width) of each key from the Rust layout, so there is one source."""
    table = LAYOUT.read_text(encoding="utf-8").split("const RUNS", 1)[1].split("\n];", 1)[0]
    runs = re.findall(r"\(([\d.]+), ([\d.]+), &\[(.*?)\]\),", table, re.S)
    found = []
    for number, (y, x, text) in enumerate(runs):
        x, y = float(x), float(y)
        for width in re.findall(r'\(\d+, "(?:\\.|[^"\\])*", ([\d.]+)\)', text):
            found.append((x, y, float(width)))
            if number == len(runs) - 1:  # The right column is filled downwards.
                y += 1
            else:
                x += float(width)
    if len(found) != 80:
        raise SystemExit(f"expected 80 keys in {LAYOUT}, found {len(found)}")
    return found


def scale(color, amount):
    return tuple(part * amount for part in color)


def add(*colors):
    return tuple(map(sum, zip(*colors)))


def ramp(stops, at):
    """Color at 0..1 on evenly spaced stops."""
    at = min(max(at, 0), 1) * (len(stops) - 1)
    low = min(int(at), len(stops) - 2)
    return add(scale(stops[low], 1 - at + low), scale(stops[low + 1], at - low))


def chance(*seed):
    """The same random number from 0 to 1 for the same seed."""
    return random.Random(repr(seed)).random()


def noise(x, y, period):
    """Smooth noise that repeats in y after `period` units."""
    column, row = math.floor(x), math.floor(y)
    fx, fy = (part * part * (3 - 2 * part) for part in (x - column, y - row))

    def corner(dx, dy):
        return chance(column + dx, (row + dy) % period)

    top = corner(0, 0) * (1 - fx) + corner(1, 0) * fx
    bottom = corner(0, 1) * (1 - fx) + corner(1, 1) * fx
    return top * (1 - fy) + bottom * fy


def fire(x, y, t):
    heat = noise(x * 0.8, y * 0.7 + t * 16, 16) * 0.7 + noise(x * 1.7, y * 1.1 + t * 32, 32) * 0.3
    heat = heat * 0.9 + y / HEIGHT * 0.9 - 0.5
    return ramp([(0, 0, 0), (0.6, 0, 0), (1, 0.25, 0), (1, 0.6, 0), (1, 0.9, 0.35)], heat)


def matrix(x, y, t):
    column = int(x)
    span = HEIGHT + 5
    falls = 2 + int(chance("speed", column) * 3)
    behind = ((t * falls + chance("start", column)) * span - y) % span
    if behind < 0.9:
        return 0.6, 1, 0.6
    return 0, max(0, 1 - behind / 5) ** 1.5, 0.05 * max(0, 1 - behind / 5)


def plasma(x, y, t):
    wave = (math.sin(x * 0.6 + t * TAU) + math.sin(y * 1.1 - t * TAU * 2)
            + math.sin((x + y) * 0.45 + t * TAU)
            + math.sin(math.hypot(x - 8, (y - 3) * 1.5) * 0.9 - t * TAU * 2))
    return hsv_to_rgb((wave / 8 + t) % 1, 1, 1)


def aurora(x, y, t):
    center = 2.6 + 1.3 * math.sin(x * 0.45 + t * TAU) + 0.6 * math.sin(x * 0.9 - t * TAU * 2)
    glow = math.exp(-((y - center) / 1.5) ** 2)
    glow *= 0.65 + 0.35 * math.sin(x * 1.3 + t * TAU * 3)
    color = ramp([(0, 1, 0.35), (0, 0.8, 0.8), (0.55, 0.1, 1)], 0.5 + (center - y) / 4)
    return add(scale(color, glow), (0, 0.01, 0.06))


def vortex(x, y, t):
    dx, dy = x - 8, (y - HEIGHT / 2) * 1.6
    far, angle = math.hypot(dx, dy), math.atan2(dy, dx)
    arm = 0.5 + 0.5 * math.cos(2 * angle + far * 0.9 - t * TAU * 3)
    return hsv_to_rgb((0.55 + far * 0.05 + t) % 1, 0.9, arm ** 2)


def scanner(x, y, t):
    """Two crossing beams, red one way and blue the other."""
    def beam(shift, color):
        phase = (t + shift) % 1 * 2
        rightward = phase < 1
        head = (phase if rightward else 2 - phase) * WIDTH
        behind = head - x if rightward else x - head
        return scale(color, math.exp(-behind / 2.2) if behind >= 0 else math.exp(behind * 2.5))
    return add(beam(0, (1, 0, 0.05)), beam(0.5, (0, 0.2, 1)))


def fireworks(x, y, t):
    total = (0, 0, 0)
    count = 7
    for shot in range(count):
        age = (t - shot / count) % 1 * count / 2.5  # Each burst lasts 2.5 launches.
        if age >= 1:
            continue
        at_x, at_y = 1.5 + 13 * chance("x", shot), 1 + 4 * chance("y", shot)
        far = math.hypot(x - at_x, y - at_y)
        ring = math.exp(-((far - age * 5.5) / 0.75) ** 2) * (1 - age) ** 1.2
        total = add(total, scale(hsv_to_rgb(shot * 0.38 % 1, 0.9, 1), ring))
    return total


def heartbeat(x, y, t):
    """Two soft beats that spread from the middle of the keyboard."""
    far = math.hypot(x - 8, (y - HEIGHT / 2) * 1.4)
    glow = 0.06
    for start, strength in ((0.05, 1), (0.27, 0.65)):
        age = (t - start - far * 0.018) % 1
        glow += strength * min(age / 0.05, 1) * math.exp(-age * 9)
    return glow, 0, glow * 0.18


def ocean(x, y, t):
    surface = 2.2 + 0.9 * math.sin(x * 0.7 - t * TAU * 2) + 0.4 * math.sin(x * 1.5 + t * TAU)
    depth = y - surface
    if depth < -0.5:
        return 0, 0, 0.03
    if depth < 0.5:
        return 0.55, 0.95, 1
    shine = 0.75 + 0.25 * math.sin(x * 1.1 + y * 2 + t * TAU * 2)
    return scale(ramp([(0, 0.7, 0.8), (0, 0.25, 0.9), (0, 0.05, 0.45)], depth / 4), shine)


def starfield(x, y, t):
    """Each key twinkles at its own time over a dark violet sky."""
    age = (t * (1 + int(chance("rate", x, y) * 3)) + chance("phase", x, y)) % 1
    twinkle = math.exp(-((age - 0.5) / 0.1) ** 2)
    color = ramp([(0.5, 0.7, 1), (1, 1, 1), (1, 0.75, 0.4)], chance("color", x, y))
    return add(scale(color, twinkle), (0.03, 0, 0.08))


# Frames in the loop of each effect.
EFFECTS = {
    fire: 64, matrix: 64, plasma: 72, aurora: 90, vortex: 64,
    scanner: 40, fireworks: 84, heartbeat: 20, ocean: 72, starfield: 72,
}


def draw(effect, t, keys):
    """One picture, with each key as a block of a single color."""
    image = Image.new("P", PICTURE, 0)
    palette = [0, 0, 0]
    brush = ImageDraw.Draw(image)
    for number, (x, y, width) in enumerate(keys, 1):
        color = effect(x + width / 2, y + 0.5, t)
        palette += [round(255 * min(max(part, 0), 1)) for part in color]
        left, right = (int(edge / WIDTH * PICTURE[0]) for edge in (x, x + width))
        top, bottom = (int(edge / HEIGHT * PICTURE[1]) for edge in (y, y + 1))
        brush.rectangle((left, top, right - 1, bottom - 1), fill=number)
    image.putpalette(palette)
    return image


def main():
    effects = {effect.__name__: (effect, count) for effect, count in EFFECTS.items()}
    names = sys.argv[1:] or list(effects)
    if unknown := [name for name in names if name not in effects]:
        raise SystemExit(f"unknown: {', '.join(unknown)}. Choose from: {', '.join(effects)}")
    keys = read_keys()
    for name in names:
        effect, count = effects[name]
        first, *rest = [draw(effect, frame / count, keys) for frame in range(count)]
        path = HERE / f"{name}.gif"
        first.save(path, save_all=True, append_images=rest, duration=DELAY_MS, loop=0)
        print(f"{path.name}: {count} frames, {count * DELAY_MS / 1000:.1f} s")


if __name__ == "__main__":
    main()
