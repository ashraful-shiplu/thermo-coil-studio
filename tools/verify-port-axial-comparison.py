"""Verify the axial Jige friction calculation on analytical port cases."""

import argparse
from copy import deepcopy
import ctypes
from functools import lru_cache
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory


def reference(case, props, steps):
    fluid = case["fluid"].upper().encode("ascii")
    diameter = case["hydraulic_diameter_m"]
    ratio = case["aspect_ratio"]
    area = diameter**2 * (1 + ratio)**2 / (4 * ratio)
    mass_flux = case["total_mass_flow_kg_s"] / (case["ports"] * area)
    poiseuille = 24 * (1 - 1.3553*ratio + 1.9467*ratio**2 - 1.7012*ratio**3
                       + 0.9564*ratio**4 - 0.2537*ratio**5)

    @lru_cache(maxsize=64)
    def properties(pressure, phase):
        return [props(key, b"P", pressure, b"Q", phase, fluid)
                for key in (b"Hmass", b"Dmass", b"VISCOSITY")]

    def state(pressure, enthalpy):
        h_l, rho_l, mu_l = properties(pressure, 0.0)
        h_v, rho_v, mu_v = properties(pressure, 1.0)
        quality = (enthalpy - h_l) / (h_v - h_l)
        alpha = 1 / (1 + (1 - quality)/quality * (rho_v/rho_l)**(2/3))
        momentum = mass_flux**2 * (quality**2/(rho_v*alpha)
                                   + (1 - quality)**2/(rho_l*(1 - alpha)))
        return quality, momentum, rho_l, rho_v, mu_l, mu_v

    def recover(total_pressure, enthalpy):
        pressure = total_pressure
        for _ in range(16):
            values = state(pressure, enthalpy)
            next_pressure = total_pressure - values[1]
            if abs(next_pressure - pressure) < 1e-8:
                return pressure, values
            pressure = next_pressure
        raise ArithmeticError("reference pressure inversion failed")

    def gradient(values):
        x, _, rho_l, rho_v, mu_l, mu_v = values
        re_l, re_v = (mass_flux * diameter / mu for mu in (mu_l, mu_v))
        f_l, f_v = (poiseuille/re if re <= 1500 else 0.046/re**0.2
                    for re in (re_l, re_v))
        base_l = 2 * f_l * mass_flux**2 / (diameter * rho_l)
        base_v = 2 * f_v * mass_flux**2 / (diameter * rho_v)
        coupling = 0.65 * x**0.68 * (1 - x)**0.43 * (mu_l/mu_v)**1.25 * (rho_v/rho_l)**0.75
        return base_v * (x**1.8 + coupling) + base_l * (1 - x)**1.8

    inlet_p = case["inlet_pressure_pa_absolute"]
    h_l, _, _ = properties(inlet_p, 0.0)
    h_v, _, _ = properties(inlet_p, 1.0)
    enthalpy = h_l + case["inlet_vapor_mass_quality"] * (h_v - h_l)
    total_pressure = inlet_p + state(inlet_p, enthalpy)[1]
    outlets = []
    for zone in case["zones"]:
        dz = zone["length_m"] / steps
        dh_dz = -4 * zone["internal_heat_flux_w_m2"] / (mass_flux * diameter)

        def derivative(momentum, z):
            _, local = recover(momentum, enthalpy + z * dh_dz)
            return -gradient(local)

        for i in range(steps):
            z = i * dz
            k1 = derivative(total_pressure, z)
            k2 = derivative(total_pressure + dz*k1/2, z + dz/2)
            k3 = derivative(total_pressure + dz*k2/2, z + dz/2)
            k4 = derivative(total_pressure + dz*k3, z + dz)
            total_pressure += dz * (k1 + 2*k2 + 2*k3 + k4) / 6
        enthalpy += zone["length_m"] * dh_dz
        pressure, values = recover(total_pressure, enthalpy)
        outlets.append((pressure, values[0]))
    return outlets


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli", type=Path)
    parser.add_argument("--coolprop", type=Path, required=True)
    args = parser.parse_args()
    dll = args.coolprop.resolve()
    fixture = (Path(__file__).resolve().parents[1] / "examples/validation/port-condensation"
               / "analytical-multiport-campaign.json")
    dataset = json.loads(fixture.read_text(encoding="utf-8"))
    assert dataset["campaign"]["evidence"] == "analytical"
    dataset["campaign"]["protocol"] = (
        "Direct HEOS and scalar Jige–Inoue–Koyama friction with 512 RK4 steps per zone "
        "supply analytical reference endpoints."
    )
    for template in tuple(dataset["cases"]):
        case = deepcopy(template)
        case["id"] += "-low-flux"
        case["source_record"] += "-low-flux"
        case["total_mass_flow_kg_s"] /= 3
        case["evaluate_jige_koyama"] = False
        for zone in case["zones"]:
            zone["internal_heat_flux_w_m2"] /= 3
        case["observed"]["effective_film_w_m2k"] = None
        dataset["cases"].append(case)
    with os.add_dll_directory(str(dll.parent)):
        props = ctypes.CDLL(str(dll)).PropsSI
    props.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_double,
                      ctypes.c_char_p, ctypes.c_double, ctypes.c_char_p]
    props.restype = ctypes.c_double

    expected = {}
    for case in dataset["cases"]:
        coarse = reference(case, props, 256)
        fine = reference(case, props, 512)
        assert max(abs(p1-p2) for (p1, _), (p2, _) in zip(coarse, fine)) < 1e-6
        expected[case["id"]] = fine
        # Reference endpoints serve as analytical observations for this replay.
        p, x = fine[-1]
        case["observed"]["outlet_pressure_pa_absolute"]["value"] = p
        case["observed"]["outlet_vapor_mass_quality"]["value"] = x
        case["observed"]["effective_film_w_m2k"] = None
        print(f"{case['id']}  reference outlet {p:.9f} Pa absolute, x={x:.12f}", flush=True)

    with TemporaryDirectory(prefix="thermocoil-axial-reference-") as directory:
        input_path, output_path = (Path(directory) / label for label in ("input.json", "result.json"))
        command = [str(args.cli.resolve()), "validate-port-sections", str(input_path),
                   "--json", str(output_path), "--compare-jige-friction"]
        for cells in (8, 16, 32, 64, 128, 256):
            for case in dataset["cases"]:
                for zone in case["zones"]:
                    zone["cells"] = cells
            input_path.write_text(json.dumps(dataset), encoding="utf-8")
            for label, backend, quality_tolerance in (
                ("embedded", [], 2e-7),
                ("native", ["--native-coolprop", "--coolprop", str(dll)], 1e-8),
            ):
                largest_p_error = largest_x_error = largest_energy = largest_momentum = 0.0
                subprocess.run(command + backend, check=True, stdout=subprocess.DEVNULL)
                report = json.loads(output_path.read_text(encoding="utf-8"))
                for case in report["cases"]:
                    candidate = case["jige_friction"]
                    assert candidate["failure"] is None, candidate["failure"]
                    predicted = candidate["prediction"]
                    assert len(predicted["zone_outlets"]) == len(expected[case["id"]])
                    for zone, (p, x) in zip(predicted["zone_outlets"], expected[case["id"]]):
                        largest_p_error = max(largest_p_error, abs(zone["pressure_pa_absolute"] - p))
                        largest_x_error = max(largest_x_error, abs(zone["vapor_mass_quality"] - x))
                    largest_energy = max(largest_energy, abs(predicted["energy_residual_w"]))
                    largest_momentum = max(largest_momentum, abs(predicted["momentum_residual_pa"]))
                print(f"{cells:3} cells per zone {label:8}  max |dp|={largest_p_error:.3g} Pa  "
                      f"max |dx|={largest_x_error:.3g}  max residuals "
                      f"{largest_energy:.3g} W, {largest_momentum:.3g} Pa", flush=True)
                if cells >= 64:
                    assert largest_p_error < 0.01 and largest_x_error < quality_tolerance
                assert largest_energy < 1e-10 and largest_momentum < 2*cells*2e-8 + 1e-8


if __name__ == "__main__":
    main()
