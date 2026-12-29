"""Compare Schmidt's plate-fin efficiency with two-dimensional conduction.

Analytical, no measured data. The sheet has a uniform film on both faces, an
isothermal collar and no heat flow across its symmetry lines. Bilinear finite
elements follow the collar and solve one repeating cell on two meshes. Needs
numpy and scipy.
"""
import argparse
from math import hypot, log, pi, sqrt, tanh

import numpy as np
from scipy.sparse import coo_matrix
from scipy.sparse.linalg import spsolve

CONDUCTIVITY = 193.0  # W/(m K), 3003-O aluminum

# Transverse pitch, longitudinal pitch, collar diameter, sheet (mm), film
# (W/(m2 K)). The solver's unit test in dry_fin.rs uses these cells.
CELLS = [
    ("staggered", 25.4, 22.0, 9.76, 0.12, 45.0),
    ("staggered", 25.4, 22.0, 9.76, 0.12, 90.0),
    ("staggered", 21.0, 18.2, 7.20, 0.10, 60.0),
    ("staggered", 21.0, 18.2, 7.20, 0.10, 120.0),
    ("staggered", 21.0, 12.7, 7.20, 0.10, 60.0),
    ("inline", 25.4, 22.0, 9.76, 0.12, 45.0),
    ("inline", 25.4, 22.0, 9.76, 0.12, 90.0),
    ("inline", 21.0, 12.7, 7.20, 0.10, 60.0),
]


def finite_elements(layout, pt, pl, d, t, film, n):
    """Fin efficiency with n elements along each side of the cell."""
    r, half = 0.5 * d, 0.5 * pt
    if layout == "inline":
        # A quarter of the rectangle around one tube. One row is the same cell.
        corners = [(0.5 * pl, 0.0), (0.5 * pl, half), (0.0, half)]
    else:
        # Half of the cell with tubes in two opposite corners, cut along their
        # bisector. Inversion maps the cut onto itself at equal temperature.
        shift = 0.5 * half * half / pl
        if shift > 0.5 * pl:
            raise ValueError("needs a longitudinal pitch of at least half the transverse one")
        corners = [(0.5 * pl + shift, 0.0), (0.5 * pl - shift, half), (0.0, half)]
    outer = [np.linspace(a, b, n, endpoint=False) for a, b in zip(corners, corners[1:])]
    outer = np.vstack(outer + [np.array([corners[-1]])])
    angle = np.arctan2(outer[:, 1], outer[:, 0])
    collar = r * np.column_stack([np.cos(angle), np.sin(angle)])
    rings, rays = 2 * n, len(outer)
    s = (np.arange(rings + 1) / rings) ** 1.3
    xy = (collar + s[:, None, None] * (outer - collar)).reshape(-1, 2)
    index = np.arange((rings + 1) * rays).reshape(rings + 1, rays)
    name = index.copy()
    if layout != "inline":
        for i in range(n + 1):
            name[-1, i] = min(index[-1, i], index[-1, n - i])

    def corners_of(a):
        return np.stack([a[:-1, :-1], a[1:, :-1], a[1:, 1:], a[:-1, 1:]], -1).reshape(-1, 4)

    x, names = xy[corners_of(index)], corners_of(name)
    stiffness, load = np.zeros((len(x), 4, 4)), np.zeros((len(x), 4))
    m2 = 2.0 * film / (CONDUCTIVITY * t)
    signs = np.array([(-1, -1), (1, -1), (1, 1), (-1, 1)])
    for u in (-1 / sqrt(3), 1 / sqrt(3)):
        for v in (-1 / sqrt(3), 1 / sqrt(3)):
            shape = 0.25 * (1 + u * signs[:, 0]) * (1 + v * signs[:, 1])
            du = 0.25 * signs[:, 0] * (1 + v * signs[:, 1])
            dv = 0.25 * signs[:, 1] * (1 + u * signs[:, 0])
            j = np.stack([np.einsum("i,eij->ej", du, x), np.einsum("i,eij->ej", dv, x)], 1)
            gradient = np.linalg.solve(j, np.broadcast_to(np.stack([du, dv]), (len(x), 2, 4)))
            weight = np.abs(np.linalg.det(j))
            stiffness += weight[:, None, None] * (
                np.einsum("eki,ekj->eij", gradient, gradient) + m2 * np.outer(shape, shape))
            load += weight[:, None] * shape
    size = len(xy)
    rows, columns = np.repeat(names, 4, axis=1).ravel(), np.tile(names, (1, 4)).ravel()
    matrix = coo_matrix((stiffness.ravel(), (rows, columns)), shape=(size, size)).tocsr()
    area = np.bincount(names.ravel(), load.ravel(), size)
    fixed = name[0]
    free = np.setdiff1d(np.unique(names), fixed)
    theta = np.zeros(size)
    theta[fixed] = 1.0
    theta[free] = spsolve(matrix[free][:, free], -matrix[free][:, fixed] @ np.ones(rays))
    return float(area @ theta / area.sum())


def exact(*cell):
    """Second-order extrapolation from two meshes."""
    coarse, fine = finite_elements(*cell, 24), finite_elements(*cell, 48)
    return fine + (fine - coarse) / 3.0


def schmidt(layout, pt, pl, d, t, film):
    r = 0.5 * d
    if layout == "staggered":
        m, l = 0.5 * pt, 0.5 * hypot(0.5 * pt, pl)
        ratio = 1.27 * m / r * sqrt(l / m - 0.3)
    else:
        m, l = 0.5 * min(pt, pl), 0.5 * max(pt, pl)
        ratio = 1.28 * m / r * sqrt(l / m - 0.2)
    x = sqrt(2.0 * film / (CONDUCTIVITY * t)) * r * (ratio - 1.0) * (1.0 + 0.35 * log(ratio))
    return tanh(x) / x


def strip(layout, pt, pl, d, t, film):
    """A straight strip of the mean fin height, a simpler estimate for comparison."""
    x = sqrt(2.0 * film / (CONDUCTIVITY * t)) * 0.5 * (sqrt(pt * pl) - d + t)
    return tanh(x) / x


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--range", action="store_true",
                        help="also scan the pitches and films of common coils")
    options = parser.parse_args()
    print("layout     Pt x Pl, mm    collar  sheet  film   exact     Schmidt          strip")
    for layout, *mm, film in CELLS:
        cell = (layout, *(x * 1e-3 for x in mm), film)
        value = exact(*cell)
        a, b = schmidt(*cell), strip(*cell)
        print(f"{layout:<9}  {mm[0]:4.1f} x {mm[1]:4.1f}    {mm[2]:5.2f}   {mm[3]:4.2f}  {film:5.1f}  {value:.5f}"
              f"   {a:.5f} {100 * (a / value - 1):+5.2f}%   {b:.5f} {100 * (b / value - 1):+5.1f}%")
    if not options.range:
        return
    for layout in ("staggered", "inline"):
        errors = {schmidt: [], strip: []}
        for pitch_ratio in (0.55, 0.6, 0.7, 0.8, 0.87, 1.0, 1.2):
            for diameter_ratio in (0.25, 0.34, 0.42):
                for film in (15.0, 40.0, 80.0, 140.0):
                    cell = (layout, 0.021, 0.021 * pitch_ratio, 0.021 * diameter_ratio, 0.1e-3, film)
                    value = exact(*cell)
                    for formula, found in errors.items():
                        found.append(100 * (formula(*cell) / value - 1))
        print(f"{layout}, Pl/Pt 0.55-1.2, collar/Pt 0.25-0.42, film 15-140 W/(m2 K), {len(errors[strip])} cells:"
              + "".join(f" {f.__name__} {min(e):+.1f} to {max(e):+.1f}%, mean {sum(e) / len(e):+.1f}%;"
                        for f, e in errors.items()))


if __name__ == "__main__":
    main()
