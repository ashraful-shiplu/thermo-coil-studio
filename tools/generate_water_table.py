"""Regenerate the bounded, HEOS liquid-water example table. Development utility."""
import csv
from pathlib import Path

import CoolProp
from CoolProp.CoolProp import PropsSI

OUTPUT = Path(__file__).resolve().parents[1] / "databases" / "water_heos.csv"
PRESSURES = tuple(range(100_000, 500_001, 50_000))
TEMPERATURES = tuple(range(278, 364))
KEYS = ("Hmass", "Smass", "Dmass", "VISCOSITY", "CONDUCTIVITY", "Cpmass")


def point(pressure, temperature):
    return [PropsSI(key, "P", pressure, "T", temperature, "HEOS::Water") for key in KEYS]


def main():
    OUTPUT.parent.mkdir(exist_ok=True)
    with OUTPUT.open("w", newline="", encoding="ascii") as file:
        writer = csv.writer(file, lineterminator="\n")
        writer.writerow(("p_pa", "t_k", *KEYS))
        table = {(p, t): point(p, t) for p in PRESSURES for t in TEMPERATURES}
        for (p, t), values in table.items():
            writer.writerow((p, t, *(format(value, ".14g") for value in values)))

    maxima = [0.0] * len(KEYS)
    pressure_step = PRESSURES[1] - PRESSURES[0]
    for p in PRESSURES[:-1]:
        for t in TEMPERATURES[:-1]:
            corners = (table[p, t], table[p, t + 1], table[p + pressure_step, t],
                       table[p + pressure_step, t + 1])
            reference = point(p + pressure_step / 2, t + 0.5)
            for i, (neighbors, exact) in enumerate(zip(zip(*corners), reference)):
                error = abs(sum(neighbors) / len(corners) - exact) / abs(exact)
                maxima[i] = max(maxima[i], error)
    print(f"CoolProp {CoolProp.__version__}, {len(table)} nodes")
    print("Maximum relative midpoint errors:", dict(zip(KEYS, maxima)))


if __name__ == "__main__":
    main()
