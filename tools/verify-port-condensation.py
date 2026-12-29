"""Replay the published rectangular-port comparison through the release CLI."""
import argparse
import csv
import json
from pathlib import Path
import statistics
import subprocess


def run_section(cli, point, cells, native):
    command = cli + [
        "port-section", "--length-m", point["test_length_m"], "--cells", str(cells),
        "--internal-heat-flux-w-m2", point["wall_value"], "--wall-film",
    ]
    for field in ("fluid", "mass_flux_kg_m2s", "hydraulic_diameter_m", "aspect_ratio", "roughness_m"):
        command.extend(("--" + field.replace("_", "-"), point[field]))
    if native:
        command.append("--native-coolprop")
    mean_pressure = float(point["pressure_pa_absolute"])
    mean_quality = float(point["vapor_mass_quality"])
    inlet_pressure = mean_pressure
    inlet_quality = mean_quality
    for _ in range(12):
        model = json.loads(subprocess.check_output(command + [
            "--pressure-pa-absolute", str(inlet_pressure),
            "--vapor-mass-quality", str(inlet_quality),
        ], text=True, encoding="utf-8"))
        outlet = model["outlet"]
        pressure_error = mean_pressure - (inlet_pressure + outlet["pressure_pa_absolute"]) / 2
        quality_error = mean_quality - (inlet_quality + outlet["vapor_mass_quality"]) / 2
        if abs(pressure_error) < 1e-4 and abs(quality_error) < 1e-9:
            return model
        inlet_pressure += pressure_error
        inlet_quality += quality_error
    raise ValueError(f"{point['id']} section reconstruction did not match the mean state")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli", type=Path)
    parser.add_argument("--coolprop", type=Path)
    parser.add_argument("--csv-out", type=Path)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--wall-film", action="store_true",
                      help="Replay published wall-film measurements and analytical curves")
    mode.add_argument("--section-cells", type=int,
                      help="Reconstruct published test sections with this many axial cells")
    mode.add_argument("--friction-comparison", action="store_true",
                      help="Compare both straight-friction models with published reduced data")
    args = parser.parse_args()
    if args.section_cells is not None and not 1 <= args.section_cells <= 4096:
        parser.error("--section-cells must be 1–4096")
    section_mode = args.section_cells is not None
    data_dir = Path(__file__).resolve().parents[1] / "examples/validation/port-condensation"
    if args.friction_comparison:
        source = data_dir / "friction-comparison-observations.csv"
    elif args.wall_film or section_mode:
        source = data_dir / "wall-film-observations.csv"
    else:
        source = data_dir / "observations.csv"
    input_fields = (
        "fluid", "pressure_pa_absolute", "vapor_mass_quality", "mass_flux_kg_m2s",
        "hydraulic_diameter_m", "aspect_ratio", "roughness_m",
    )
    groups = {}
    comparison = []
    with source.open(encoding="utf-8", newline="") as data:
        for point in csv.DictReader(data):
            cli = [str(args.cli.resolve())]
            if args.coolprop:
                cli += ["--coolprop", str(args.coolprop.resolve())]
            if section_mode:
                if not point["test_length_m"]:
                    continue
                model = run_section(cli, point, args.section_cells, bool(args.coolprop))
                section_data = {
                    "cells": args.section_cells,
                    "modeled_inlet_pressure_pa_absolute": model["inlet"]["pressure_pa_absolute"],
                    "modeled_outlet_pressure_pa_absolute": model["outlet"]["pressure_pa_absolute"],
                    "modeled_inlet_quality": model["inlet"]["vapor_mass_quality"],
                    "modeled_outlet_quality": model["outlet"]["vapor_mass_quality"],
                    "modeled_momentum_residual_pa": model["momentum_residual_pa"],
                }
                predictions = [
                    ("Kim–Mudawar", model["kim_mudawar_effective_film_w_m2k"], section_data),
                    ("Jige–Koyama", model["jige_koyama_effective_film_w_m2k"], section_data),
                ]
            else:
                cli.append("port-condensation")
                for key in input_fields:
                    cli.extend(("--" + key.replace("_", "-"), point[key]))
                if args.wall_film:
                    cli.extend(("--" + point["wall_boundary"], point["wall_value"]))
                if args.friction_comparison:
                    cli.append("--compare-jige-friction")
                if args.coolprop:
                    cli.append("--native-coolprop")
                model = json.loads(subprocess.check_output(cli, text=True, encoding="utf-8"))
                transport = model["transport"]
                metric = point["observable"]
                if args.wall_film:
                    film = model["jige_koyama_film"]
                    predictions = [
                        ("Kim–Mudawar", transport[metric], {}),
                        ("Jige–Koyama", film[metric], film),
                    ]
                elif args.friction_comparison:
                    predictions = [
                        ("Kim–Mudawar", transport[metric], {}),
                        ("Jige–Inoue–Koyama", model["jige_friction"][metric], {}),
                    ]
                else:
                    predictions = [("Kim–Mudawar", transport[metric], {"regime": transport["regime"]})]
            for correlation, predicted, details in predictions:
                observed = float(point["reference"] if args.wall_film or section_mode
                                 else point["measured"])
                error = 100 * (predicted / observed - 1)
                label = point["source"]
                metadata = details
                if args.wall_film:
                    metadata = {
                        "predicted_wall_subcooling_k": details.get("wall_subcooling_k"),
                        "predicted_internal_heat_flux_w_m2": details.get("internal_heat_flux_w_m2"),
                        "heat_flux_residual_w_m2": details.get("heat_flux_residual_w_m2"),
                    }
                if args.wall_film or section_mode:
                    label = f"{label} {point['evidence']} {correlation}"
                    metadata = {"film_correlation": correlation, **metadata}
                elif args.friction_comparison:
                    label = f"{label} G={point['mass_flux_kg_m2s']} {correlation}"
                    metadata = {"friction_correlation": correlation}
                group = label, point["fluid"], point["observable"]
                groups.setdefault(group, []).append(error)
                comparison.append({
                    **point, "predicted": predicted, "percent_error": error,
                    **metadata, "provider_version": model["provider_version"],
                })
    for (reference, fluid, metric), errors in groups.items():
        print(f"{reference} {fluid:5s} {metric:23s} n={len(errors):2d}  "
              f"bias={statistics.mean(errors):+6.1f}%  "
              f"MAPE={statistics.mean(abs(x) for x in errors):5.1f}%  "
              f"range=[{min(errors):+.1f}%, {max(errors):+.1f}%]")
    if args.csv_out:
        with args.csv_out.open("w", encoding="utf-8", newline="") as output:
            writer = csv.DictWriter(output, comparison[0].keys())
            writer.writeheader()
            writer.writerows(comparison)


if __name__ == "__main__":
    main()
