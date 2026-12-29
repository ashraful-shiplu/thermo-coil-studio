"""Generate and check the R134a saturation table using CoolProp HEOS (development only)."""

import argparse
import csv
from pathlib import Path

import CoolProp
from CoolProp.CoolProp import PropsSI

FLUID = "HEOS::R134a"
KEYS = ("Hmass", "Smass", "Dmass", "VISCOSITY", "CONDUCTIVITY", "Cpmass")
PRESSURES = range(600_000, 1_400_001, 5_000)
OUTPUT = Path(__file__).resolve().parents[1] / "databases" / "r134a_saturation_heos.csv"


def sample(p):
    return [PropsSI("T", "P", p, "Q", 0, FLUID)] + [
        PropsSI(key, "P", p, "Q", q, FLUID)
        for q in (0, 1)
        for key in KEYS
    ]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--evaporation", action="store_true", help="Generate the lower-pressure saturation grid.")
    args = parser.parse_args()
    pressures = range(350_000, 600_001, 5_000) if args.evaporation else PRESSURES
    output = OUTPUT.with_name("r134a_evaporation_heos.csv") if args.evaporation else OUTPUT
    if CoolProp.__version__ != "8.0.0":
        raise RuntimeError("Regeneration requires the documented CoolProp 8.0.0 backend.")
    columns = ["t_k"] + [f"{phase}_{key}" for phase in ("liquid", "vapor") for key in KEYS]
    rows = [sample(p) for p in pressures]
    with output.open("w", newline="", encoding="ascii") as file:
        writer = csv.writer(file, lineterminator="\n")
        writer.writerow(["p_pa", *columns])
        for p, values in zip(pressures, rows):
            writer.writerow([p, *[format(value, ".15g") for value in values]])
    worst = [0.0] * len(columns)
    for p, lower, upper in zip(pressures, rows, rows[1:]):
        for i, (a, b, direct) in enumerate(zip(lower, upper, sample(p + 2_500))):
            worst[i] = max(worst[i], abs(0.5 * (a + b) - direct) / abs(direct))
    print(f"CoolProp {CoolProp.__version__}, {len(rows)} saturation pressures")
    print(f"Critical pressure: {PropsSI('PCRIT', FLUID):.12g} Pa")
    print("Maximum sampled relative midpoint errors:", dict(zip(columns, worst)))


if __name__ == "__main__":
    main()
