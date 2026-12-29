"""Convert the published Taylor (2004) Appendix I Coil C record to SI."""

import json
from pathlib import Path

from build_saglia_2018_campaign import saturation_pressure


ROOT = Path(__file__).resolve().parents[1]
THESIS = "https://hdl.handle.net/1853/4890"
INCH = 0.0254
LB_PER_HOUR_TO_KG_PER_SECOND = 0.45359237 / 3600
SAMPLES = 30


def fahrenheit_to_kelvin(value):
    return 273.15 + (value - 32.0) * 5 / 9


def circuit_layout():
    # Three hairpins per circuit, with water entering on the downstream row.
    # Hairpins join tubes 1-2, 3-4, ... of one row. Each block of six tube
    # positions holds two circuits: two downstream hairpins and one upstream,
    # then one downstream and two upstream. The exact routing for Coil C is
    # not published.
    branches = []
    for base in range(0, 18, 6):
        routes = [
            [(1, base), (1, base + 1), (1, base + 2), (1, base + 3), (0, base + 1), (0, base)],
            [(1, base + 4), (1, base + 5), (0, base + 3), (0, base + 2), (0, base + 5), (0, base + 4)],
        ]
        for passes in routes:
            branches.append({
                "inlet_loss_k": 0.0,
                "passes": [
                    {"row": row, "position": position, "reverse_axial": index % 2 == 1}
                    for index, (row, position) in enumerate(passes)
                ],
            })
    return {"branches": branches}


def main():
    # Sums of the 30 one-minute records numbered 19–48 on thesis page 100.
    water_in_f = 3379.4 / SAMPLES
    water_out_f = 3259.6 / SAMPLES
    air_in_f = 2423.5 / SAMPLES
    air_out_f = 2913.2 / SAMPLES
    water_mass_lb_h = 187209 / SAMPLES
    air_mass_lb_h = 186181 / SAMPLES
    air_duty_kw = 221.02 / SAMPLES
    barometric_pressure_pa = 29.17 * 3386.389
    relative_humidity = 0.59
    air_temperature = fahrenheit_to_kelvin(air_in_f)
    vapor_pressure = relative_humidity * saturation_pressure(air_temperature)
    humidity_ratio = 0.621945 * vapor_pressure / (barometric_pressure_pa - vapor_pressure)

    base = ROOT / "examples/dry-predicted-airside.thermocoil.json"
    project = json.loads(base.read_text(encoding="utf-8"))
    project.update(
        name="Taylor Coil C dry reconstruction",
        notes="Published dimensions, circuit count and airflow direction. The flat envelope, exact hairpin route, tube ID, water absolute inlet pressure, smooth wall and zero connector K are reconstruction assumptions.",
        circuit_layout=circuit_layout(),
    )
    project["geometry"].update(
        finned_length_m=18 * INCH, rows=2, tubes_per_row=18,
        transverse_pitch_m=INCH, longitudinal_pitch_m=0.77 * INCH,
        outside_diameter_m=0.375 * INCH, inside_diameter_m=0.335 * INCH,
        roughness_m=0.0, envelope={"height_m": 18 * INCH, "depth_m": 2 * 0.77 * INCH},
    )
    project["geometry"]["fin"].update(pitch_m=INCH / 21, thickness_m=0.005 * INCH)
    project["fluid"].update(
        mass_flow_kg_s=water_mass_lb_h * LB_PER_HOUR_TO_KG_PER_SECOND,
        state={"pair": "pt", "pressure_pa": 200000, "temperature_k": fahrenheit_to_kelvin(water_in_f)},
    )
    project["air"].update(
        pressure_pa=barometric_pressure_pa, dry_bulb_k=air_temperature,
        humidity={"kind": "relative_humidity", "value": relative_humidity},
        dry_air_mass_flow_kg_s=air_mass_lb_h * LB_PER_HOUR_TO_KG_PER_SECOND / (1 + humidity_ratio),
    )
    project["setup"].update(bend_loss_k=0.0, segments_per_leg=32)
    observations = {
        "heat_to_air_w": 1000 * air_duty_kw,
        "air_outlet_temperature_k": fahrenheit_to_kelvin(air_out_f),
        "fluid_outlet_temperature_k": fahrenheit_to_kelvin(water_out_f),
        "air_pressure_loss_pa": 0.44 * 249.08891,
    }
    dataset = {
        "format": "thermocoil-validation/1",
        "campaign": {
            "id": "taylor-2004-coil-c",
            "evidence": "experimental",
            "scope": "reconstructed_coil",
            "source": f"Creed Taylor (2004), Georgia Institute of Technology, {THESIS}, Tables 3.1–3.3 and Appendix I",
            "protocol": "One aggregate of Appendix I runs 19–48 (10 May 2004). Compare reported air-side duty, outlet temperatures and measured pressure drop across the coil. The instrument accuracy limits do not establish per-observation standard uncertainties. A two-row dry reconstruction uses the original Wang correlation without fitting.",
        },
        "cases": [{
            "id": "coil-c-runs-19-48",
            "source_record": "Appendix I, p. 100, Coil C, runs 19–48 (13:08:06–13:37:06)",
            "regime": "dry, cross-counterflow reconstruction",
            "notes": "The recorded air mass flow is interpreted as moist-air mass and converted to a dry-air basis. The room barometer supplies the approximate coil inlet air pressure. Flat fins approximate the rippled leading and trailing edges. The tube-side pressure drop is excluded because the routing and local and header losses are unreported.",
            "project": project,
            "observations": [
                {"metric": metric, "measured": value} for metric, value in observations.items()
            ],
        }],
    }
    destination = ROOT / "examples/validation/taylor-2004"
    destination.mkdir(parents=True, exist_ok=True)
    (destination / "dry.json").write_text(json.dumps(dataset, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
