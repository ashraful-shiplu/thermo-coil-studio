"""Generate the bounded R32 and R410A condenser tables from CoolProp HEOS."""

import csv
from pathlib import Path

import CoolProp as CP

from generate_r134a_single_phase import OFFSETS, sample

DIRECTORY = Path(__file__).resolve().parents[1] / "databases"
PROPERTIES = ("h_j_kg", "s_j_kgk", "density_kg_m3", "viscosity_pa_s", "conductivity_w_mk", "cp_j_kgk")


def endpoints(state, pressure):
    values = []
    for quality in (0, 1):
        state.update(CP.PQ_INPUTS, pressure, quality)
        values.extend((state.T(), state.hmass(), state.smass(), state.rhomass(),
                       state.viscosity(), state.conductivity(), state.cpmass()))
    return values


def write(name, columns, rows):
    with (DIRECTORY / name).open("w", newline="", encoding="ascii") as file:
        writer = csv.writer(file, lineterminator="\n")
        writer.writerow(columns)
        for row in rows:
            writer.writerow(format(value, ".15g") for value in row)


def main():
    if CP.__version__ != "8.0.0":
        raise RuntimeError("Regeneration requires CoolProp 8.0.0")
    for fluid in ("R32", "R410A"):
        state = CP.AbstractState("HEOS", fluid)
        saturation_header = ["p_pa"] + [f"{phase}_{field}" for phase in ("liquid", "vapor")
                                         for field in ("t_k", *PROPERTIES)]
        write(f"{fluid.lower()}_saturation_heos.csv", saturation_header,
              ((p, *endpoints(state, p)) for p in range(2_000_000, 3_000_001, 5_000)))
        write(f"{fluid.lower()}_single_phase_heos.csv", ("p_pa", "offset_k", *PROPERTIES),
              ((p, d, *sample(state, p, d)) for p in range(2_000_000, 3_000_001, 20_000)
               for d in OFFSETS))
        print(f"{fluid} critical pressure {state.p_critical():.10f} Pa")


if __name__ == "__main__":
    main()
