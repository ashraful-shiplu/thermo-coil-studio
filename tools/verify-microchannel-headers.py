"""Reconstruct distributed rail losses and balances from rating JSON."""

import argparse
import json
import math
from pathlib import Path


def reconstruct(result):
    report = result["microchannel"]["passes"][0]
    headers = report["distributed_headers"]
    core = result["inputs"]["microchannel"]
    config = core["distributed_headers"]
    layout = config.get("layout", "opposite_end")
    same_end = layout == "same_end"
    assert headers.get("layout", "opposite_end") == layout
    tubes = report["tubes"]
    stations = headers["stations"]
    assert [s["position"] for s in stations] == [t["position"] for t in tubes]
    masses = [tube["mass_flow_kg_s"] for tube in tubes]
    total = math.fsum(masses)
    supply = [math.fsum(masses[i:]) for i in range(len(tubes))]
    collection = supply if same_end else [math.fsum(masses[:i+1]) for i in range(len(tubes))]
    discharge = 0 if same_end else len(tubes) - 1
    expect(total, result["inputs"]["fluid"]["mass_flow_kg_s"], 2e-15)
    expect(stations[0]["supply_absolute_pa"], result["fluid_in"]["pressure_pa"], 1e-9)
    expect(stations[discharge]["collector_absolute_pa"], report["mixed_out"]["pressure_pa"], 1e-9)

    columns = ("friction_pa", "bends_pa", "acceleration_pa")
    max_component_difference = 0.0
    paths = {}
    for rail, flows, flow_column in (
        ("supply", supply, "supply_incoming_kg_s"),
        ("collector", collection, "collector_outgoing_kg_s"),
    ):
        reverse = rail == "collector" and same_end
        direction = -1 if reverse else 1
        field = rail + ("_to_previous" if reverse else "_to_next")
        reference = rail + "_reference_"
        density = headers[reference + "density_kg_m3"]
        viscosity = headers[reference + "viscosity_pa_s"]
        diameter = config[rail]["inside_diameter_m"]
        roughness = config[rail]["roughness_m"] / diameter
        coefficient = config[rail]["run_loss_k"]
        area = math.pi * diameter**2 / 4
        losses = {}
        for i, station in enumerate(stations):
            expect(station[flow_column], flows[i], 2e-15)
            target = i + direction
            if not 0 <= target < len(stations):
                assert field not in station
                continue
            u, v = (flow / (area * density) for flow in (flows[i], flows[target]))
            re = min(u, v) * density * diameter / viscosity
            if re < 1000:
                factor = 64 / re
            else:
                a = (2.457 * math.log(1 / ((7 / re)**0.9 + 0.27 * roughness)))**16
                b = (37530 / re)**16
                factor = (64**12 / re**12 + 8**12 / (a + b)**1.5)**(1/12)
            terms = (
                density / 2 * min(u, v)**2 * factor * core["transverse_pitch_m"] / diameter,
                density / 2 * max(u, v)**2 * coefficient,
                density / 2 * (v - u) * (v + u),
            )
            for column, reference_value in zip(columns, terms):
                value = station[field][column]
                expect(value, reference_value, 1e-10)
                max_component_difference = max(max_component_difference, abs(value - reference_value))
            pressure_field = rail + "_absolute_pa"
            expect(station[pressure_field] - stations[target][pressure_field], sum(terms), 1e-8)
            losses[i] = terms
        paths[rail] = losses

    candidates = []
    equivalent = []
    for i, (station, tube) in enumerate(zip(stations, tubes)):
        supply_spans = [paths["supply"][s] for s in range(i)]
        to_discharge = range(i, discharge, -1 if same_end else 1)
        collector_spans = [paths["collector"][s] for s in to_discharge]
        candidate = tube["fluid_out"]["pressure_pa"] - sum(map(sum, collector_spans))
        expect(station["outlet_candidate_absolute_pa"], candidate, 1e-8)
        candidates.append(candidate)
        equivalent.append([sum(t[k] for t in supply_spans + collector_spans) for k in range(3)])
    expect(report["outlet_pressure_spread_pa"], max(candidates) - min(candidates), 1e-8)
    expect(result["fluid_out"]["pressure_pa"],
           math.fsum(m*p for m, p in zip(masses, candidates)) / total, 1e-8)
    for i, column in enumerate(columns):
        component = math.fsum(m*loss[i] for m, loss in zip(masses, equivalent)) / total
        expect(headers["equivalent_header_pressure"][column], component, 1e-9)
        tube_component = math.fsum(m*t["pressure"][column] for m, t in zip(masses, tubes)) / total
        expect(result["pressure"][column], tube_component + component, 1e-8)
    mixed_h = math.fsum(m*t["fluid_out"]["enthalpy_j_kg"] for m, t in zip(masses, tubes)) / total
    expect(report["mixed_out"]["enthalpy_j_kg"], mixed_h, 1e-8)
    expect(result["heat_to_air_w"], total * (result["fluid_in"]["enthalpy_j_kg"] - mixed_h), 1e-7)
    return max_component_difference


def expect(actual, reference, tolerance):
    if abs(actual - reference) > tolerance or not math.isfinite(actual):
        raise ValueError(f"{actual} differs from {reference} by more than {tolerance}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("ratings", nargs="+", type=Path)
    for path in parser.parse_args().ratings:
        result = json.loads(path.read_text(encoding="utf-8-sig"))
        difference = reconstruct(result)
        print(f"{path.name} maximum rail component difference {difference:.3g} Pa")


if __name__ == "__main__":
    main()
