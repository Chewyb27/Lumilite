#!/usr/bin/env python3
"""life.py -- a tiny Conway's Game of Life with random soup.

Self-contained, stdlib only. Usage:

    python life.py [--seed N] [--rows R] [--cols C] [--gens G]
                   [--pattern glider|pulsar|r-pentomino|soup]

Starts from a random "soup" (or one of a few named patterns), simulates
the chosen number of generations, and prints each frame with a small
population histogram on the side.
"""

import argparse
import random
import sys

DEAD, ALIVE = ".", "#"

PATTERNS = {
    # relative offsets, will be stamped centred on the grid
    "glider": [(0, 0), (1, 0), (2, 1), (0, 2), (1, 2)],
    "r-pentomino": [(1, 0), (2, 0), (0, 1), (1, 1), (1, 2)],
    "pulsar": None,  # handled specially below
}

PULSAR_POINTS = [
    (2, 0), (3, 0), (4, 0), (8, 0), (9, 0), (10, 0),
    (0, 2), (5, 2), (7, 2), (12, 2),
    (0, 3), (5, 3), (7, 3), (12, 3),
    (0, 4), (5, 4), (7, 4), (12, 4),
    (2, 5), (3, 5), (4, 5), (8, 5), (9, 5), (10, 5),
    (2, 7), (3, 7), (4, 7), (8, 7), (9, 7), (10, 7),
    (0, 8), (5, 8), (7, 8), (12, 8),
    (0, 9), (5, 9), (7, 9), (12, 9),
    (0, 10), (5, 10), (7, 10), (12, 10),
    (2, 12), (3, 12), (4, 12), (8, 12), (9, 12), (10, 12),
]


def make_grid(rows, cols, fill):
    return [[fill if random.random() < 0.27 else 0 for _ in range(cols)]
            for _ in range(rows)]


def stamp(grid, rows, cols, points):
    """Stamp pattern points centred in the grid."""
    max_r = max(p[0] for p in points) + 1
    max_c = max(p[1] for p in points) + 1
    r0 = rows // 2 - max_r // 2
    c0 = cols // 2 - max_c // 2
    for r, c in points:
        rr, cc = r0 + r, c0 + c
        if 0 <= rr < rows and 0 <= cc < cols:
            grid[rr][cc] = 1


def step(grid):
    rows, cols = len(grid), len(grid[0])
    out = [[0] * cols for _ in range(rows)]
    for r in range(rows):
        for c in range(cols):
            n = 0
            for dr in (-1, 0, 1):
                for dc in (-1, 0, 1):
                    if dr == 0 and dc == 0:
                        continue
                    rr, cc = r + dr, c + dc
                    # toroidal wrap: the soup never runs out of neighbours
                    n += grid[rr % rows][cc % cols]
            alive = grid[r][c]
            out[r][c] = 1 if (alive and n in (2, 3)) or (not alive and n == 3) else 0
    return out


def population(grid):
    return sum(sum(row) for row in grid)


def render(grid, gen, pop, prev_pop, rows, cols):
    bar_len = 12
    delta = pop - prev_pop
    sign = "+" if delta > 0 else ("-" if delta < 0 else "=")
    width = max(0, min(bar_len, abs(delta)))
    bar = sign * width
    header = f"gen {gen:>3}  pop {pop:>4}  {bar}"
    lines = [header]
    for row in grid:
        lines.append("".join(DEAD if cell == 0 else ALIVE for cell in row))
    # tiny side histogram: density of each row
    hist = []
    for row in grid:
        d = sum(row) / cols
        hist.append("#" * int(d * 20))
    lines.append("row density | " + "\nrow density | ".join(hist))
    return "\n".join(lines)


def main():
    ap = argparse.ArgumentParser(description="Tiny Game of Life")
    ap.add_argument("--seed", type=int, default=None, help="random seed")
    ap.add_argument("--rows", type=int, default=16)
    ap.add_argument("--cols", type=int, default=40)
    ap.add_argument("--gens", type=int, default=15)
    ap.add_argument("--pattern", default="soup",
                    choices=["soup", "glider", "pulsar", "r-pentomino"])
    args = ap.parse_args()

    if args.seed is not None:
        random.seed(args.seed)

    if args.pattern == "soup":
        grid = make_grid(args.rows, args.cols, 1)
    else:
        grid = make_grid(args.rows, args.cols, 0)
        pts = PULSAR_POINTS if args.pattern == "pulsar" else PATTERNS[args.pattern]
        stamp(grid, args.rows, args.cols, pts)

    prev_pop = population(grid)
    print(render(grid, 0, prev_pop, prev_pop, args.rows, args.cols))
    for gen in range(1, args.gens + 1):
        grid = step(grid)
        pop = population(grid)
        print(render(grid, gen, pop, prev_pop, args.rows, args.cols))
        prev_pop = pop

    final = population(grid)
    print(f"\nfinished after {args.gens} generations: population {final}"
          f" ({100.0 * final / (args.rows * args.cols):.1f}% of the torus)")
    return 0


if __name__ == "__main__":
    sys.exit(main())