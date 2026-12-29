"""Regenerate bounded single-phase R134a HEOS values with CoolProp 8.0.0."""
import argparse
import csv
from pathlib import Path

import CoolProp as CP

PRESSURES = range(600_000, 1_400_001, 20_000)
OFFSETS = (*range(-30, 0, 2), *range(2, 61, 2))
OUTPUT = Path(__file__).resolve().parents[1] / "databases" / "r134a_single_phase_heos.csv"


def sample(state, pressure, offset):
    state.update(CP.PQ_INPUTS, pressure, float(offset > 0))
    if offset:
        state.update(CP.PT_INPUTS, pressure, state.T() + offset)
    return (state.hmass(), state.smass(), state.rhomass(), state.viscosity(),
            state.conductivity(), state.cpmass())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--evaporator", action="store_true", help="Generate low-pressure vapor branches.")
    args = parser.parse_args()
    step = 10_000 if args.evaporator else 20_000
    pressures = range(350_000, 600_001, step) if args.evaporator else PRESSURES
    offsets = range(2, 61, 2) if args.evaporator else OFFSETS
    output = OUTPUT.with_name("r134a_evaporator_vapor_heos.csv") if args.evaporator else OUTPUT
    if CP.__version__ != "8.0.0":
        raise RuntimeError("Expected CoolProp 8.0.0")
    state = CP.AbstractState("HEOS", "R134a")
    data = {(p, offset): sample(state, p, offset) for p in pressures for offset in offsets}
    with output.open("w", newline="", encoding="ascii") as file:
        writer = csv.writer(file, lineterminator="\n")
        writer.writerow(("p_pa", "offset_k", "h_j_kg", "s_j_kgk", "density_kg_m3",
                         "viscosity_pa_s", "conductivity_w_mk", "cp_j_kgk"))
        for (pressure, offset), row in data.items():
            writer.writerow((pressure, offset, *(format(value, ".15g") for value in row)))
    maxima = [0.0] * 6
    for p in pressures[:-1]:
        for d in range(0 if args.evaporator else -30, 60, 2):
            vapor = d >= 0
            def node(pressure, offset):
                if offset == 0:
                    state.update(CP.PQ_INPUTS, pressure, float(vapor))
                    return (state.hmass(), state.smass(), state.rhomass(),
                            state.viscosity(), state.conductivity(), state.cpmass())
                return data[pressure, offset]
            corners = (node(p, d), node(p, d + 2), node(p + step, d), node(p + step, d + 2))
            exact = sample(state, p + step // 2, d + 1)
            for i, (values, reference) in enumerate(zip(zip(*corners), exact)):
                maxima[i] = max(maxima[i], abs(sum(values) * 0.25 - reference) / abs(reference))
    print(f"{len(data)} HEOS states, midpoint relative errors in column order {maxima}")


if __name__ == "__main__":
    main()
