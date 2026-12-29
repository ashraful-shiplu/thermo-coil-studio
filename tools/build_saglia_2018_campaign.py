"""Prepare numeric observations and disclosed solver inputs from Saglia (2018)."""

from copy import deepcopy
import json
from math import exp, log, pi, sqrt
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
DEST = ROOT / "examples/validation/saglia-2018"
THESIS = "Pietro Saglia (2018), University of Padua, https://hdl.handle.net/20.500.14242/173020"
LENGTH, HEIGHT, DEPTH = 0.234, 0.155, 0.088
TUBES, FIN_COUNT, THICKNESS = 24, 117, 0.00012
OD, COLLAR = 0.00952, 0.00976
AIR_PRESSURE, WATER_PRESSURE = 101325, 200000
FIN_CONDUCTIVITY = 193.0


def saturation_pressure(t):
    """ASHRAE liquid-water saturation pressure in Pa for these inlets."""
    return exp(-5800.2206 / t + 1.3914993 - 0.048640239 * t
               + 4.1764768e-5 * t**2 - 1.4452093e-8 * t**3 + 6.5459673 * log(t))


def dry_air_mass_flow(volume_flow, t, vapor_pressure):
    return volume_flow * (AIR_PRESSURE - vapor_pressure) / (287.042 * t)


def effective_dry_film(local_film):
    """Independent finite-volume evaluation of the specified dry annulus."""
    tube_area = TUBES * pi * COLLAR * (LENGTH - FIN_COUNT * THICKNESS)
    fin_area = 2 * FIN_COUNT * (HEIGHT * DEPTH - TUBES * pi * COLLAR**2 / 4)
    nodes = 24
    r0 = COLLAR / 2
    ro = sqrt(HEIGHT * DEPTH / (TUBES * pi))
    step = log(ro / r0) / (nodes - 1)
    faces = [r0] + [r0 * exp((i + 0.5) * step) for i in range(nodes - 1)] + [ro]
    areas = [2 * pi * TUBES * FIN_COUNT * (b**2 - a**2) for a, b in zip(faces, faces[1:])]
    coupling = 2 * pi * FIN_CONDUCTIVITY * THICKNESS * TUBES * FIN_COUNT / step

    # Reduce the adiabatic-tip resistor ladder back to a prescribed unit base.
    admittance = 0.0
    for area in reversed(areas[1:]):
        tip_load = local_film * area + admittance
        admittance = coupling * tip_load / (coupling + tip_load)
    conductance = local_film * (tube_area + areas[0]) + admittance
    return conductance / (tube_area + fin_area)


def local_film(target):
    tube_area = TUBES * pi * COLLAR * (LENGTH - FIN_COUNT * THICKNESS)
    fin_area = 2 * FIN_COUNT * (HEIGHT * DEPTH - TUBES * pi * COLLAR**2 / 4)
    lower, upper = target, target * (tube_area + fin_area) / tube_area
    for _ in range(52):
        mid = (lower + upper) / 2
        if effective_dry_film(mid) < target:
            lower = mid
        else:
            upper = mid
    return (lower + upper) / 2


def make_case(case_id, record, project, observations, notes, wet=False):
    return {
        "id": case_id,
        "source_record": record,
        "regime": "dehumidifying, circuit reconstructed" if wet else "dry component",
        "notes": notes,
        "project": project,
        "observations": [{"metric": metric, "measured": value} for metric, value in observations],
    }


def main():
    base = json.loads((ROOT / "examples/dry-predicted-airside.thermocoil.json").read_text(encoding="utf-8"))
    base["geometry"].update(
        finned_length_m=LENGTH, transverse_pitch_m=0.025, longitudinal_pitch_m=0.0215,
        outside_diameter_m=OD, inside_diameter_m=OD - 2 * 0.000711, roughness_m=0.0,
        envelope={"height_m": HEIGHT, "depth_m": DEPTH},
    )
    base["geometry"]["fin"].update(pitch_m=0.002, thickness_m=THICKNESS)
    base["fluid"]["state"]["pressure_pa"] = WATER_PRESSURE
    base["setup"].update(bend_loss_k=0.0, segments_per_leg=32)
    base["notes"] = (
        "Table 6.1 dimensions. Unreported absolute pressures use 101325 Pa for air and 200000 Pa for water. "
        "Smooth tubes, zero connector K, catalog metal properties and the built-in increasing-air-row serial circuit "
        "are reconstruction assumptions. No pressure loss validation."
    )
    dry = []
    for i, (speed, coefficient) in enumerate(zip(
        (0.82, 1.16, 1.56, 1.71, 1.94, 2.30, 2.71), (24, 33, 44, 48, 54, 62, 71)
    ), 1):
        p = deepcopy(base)
        p["name"] = f"Saglia dry film at {speed:g} m/s"
        p["fluid"]["state"]["temperature_k"] = 328.15
        p["fluid"]["mass_flow_kg_s"] = 0.068
        t = 299.15
        p["air"].update(
            dry_bulb_k=t, humidity={"kind": "relative_humidity", "value": 0.5},
            dry_air_mass_flow_kg_s=dry_air_mass_flow(speed * LENGTH * HEIGHT, t, 0.5 * saturation_pressure(t)),
        )
        dry.append(make_case(
            f"dry-{i}", f"Table 6.5, column {i}, {speed:g} m/s", p,
            [("dry_effective_air_film_w_m2k", coefficient)],
            "Published reduced coefficient includes external surface efficiency and is independent of Wang's development data.",
        ))

    wet = []
    for i, (humidity, sensible, total) in enumerate(
        ((0.030, 768, 919), (0.041, 606, 1496), (0.050, 434, 2020), (0.053, 389, 2143)), 1
    ):
        p = deepcopy(base)
        p["name"] = f"Saglia wet coil at {1000 * humidity:g} g/kg dry air"
        p["fluid"]["state"]["temperature_k"] = 298.15
        p["fluid"]["mass_flow_kg_s"] = 0.050
        t = 316.15
        volume_flow = 250 / 3600
        p["air"].update(
            dry_bulb_k=t, humidity={"kind": "humidity_ratio", "value": humidity},
            dry_air_mass_flow_kg_s=dry_air_mass_flow(volume_flow, t, AIR_PRESSURE * humidity / (0.621945 + humidity)),
        )
        speed = volume_flow / (LENGTH * HEIGHT)
        p["setup"].update(
            model="wet_chilled_water", airside_model="prescribed",
            air_film_w_m2k=local_film(28.88 * speed**0.921),
            wet_mass_transfer={"lewis_factor": 0.5, "source": THESIS + ", section 6.5.1"},
        )
        wet.append(make_case(
            f"wet-{i}", f"Table 6.6, row {i}, {1000 * humidity:g} g/kg", p,
            [("heat_to_air_w", -total), ("sensible_heat_to_air_w", -sensible)],
            "Published cooling duties converted to signed heat-to-air. Total reported duty reconciles both measured streams.",
            wet=True,
        ))

    DEST.mkdir(parents=True, exist_ok=True)
    for key, scope, table, cases, protocol in (
        ("dry", "component", "Tables 6.1, 6.2, and 6.5",
         dry, "Compare the dry effective external film. Table 6.5 uses LMTD data reduction, internal convection and external surface efficiency. No pointwise coefficient uncertainty is published."),
        ("wet", "reconstructed_coil", "Tables 6.1, 6.3, and 6.6",
         wet, "Use the reported dry film fit (Eq. 6.12) at measured volumetric flow and the published non-unit Lewis factor. The circuit, absolute pressures and connector K are assumptions. Table 6.4 does not specify standard uncertainties for the exact reconciled total or sensible quantities in Table 6.6."),
    ):
        dataset = {
            "format": "thermocoil-validation/1",
            "campaign": {"id": f"saglia-2018-plain-fin-{key}", "evidence": "experimental",
                         "scope": scope, "source": f"{THESIS}, {table}", "protocol": protocol},
            "cases": cases,
        }
        (DEST / f"{key}.json").write_text(json.dumps(dataset, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
