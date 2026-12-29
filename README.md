# ThermoCoil Studio

ThermoCoil Studio rates and sizes heat exchanger coils: fin-and-tube and microchannel condensers, evaporators and water coils. It is a desktop app and a command-line program, written in Rust. A rating follows the refrigerant or water segment by segment along every circuit and closes the energy, mass and pressure balances of both streams.

> [!IMPORTANT]
> Results are design estimates. The films, the friction and two complete water coils have been compared with published measurements. No complete condenser or evaporator has been compared with an independent test yet. Read [what has been verified](docs/validation.md) and the [known limitations](docs/known-limitations.md) before you rely on a result.

## What it covers

| Area | Scope |
| --- | --- |
| Condensers | R134a, R32 and R410A in round tubes, and R32 and R410A in microchannels, from hot vapor to subcooled liquid |
| Evaporators | R32 and R410A in round tubes from subcooled liquid to superheated vapor, and in microchannels up to dryout, dry or with condensation from the air. R134a in plain tubes at low or high vapor quality |
| Water coils | Heating and cooling, dry, partly wet or fully wet |
| Fins | Plain, herringbone, louvered and slit fins on round tubes, louvered fins on flat tubes. For most of them the air film follows from the geometry and the airflow, and for many the air pressure loss too |
| Tubes and shape | Smooth or [inner-grooved tubes](docs/physics-models.md#inner-grooved-tubes), [rows of different length](docs/physics-models.md#tube-rows-of-different-length), [bent coils](docs/physics-models.md#bent-coils) and [two coil segments](docs/physics-models.md#two-coil-segments) |
| Circuits | Up to 64 parallel circuits with or against the air, Y-joints, subcooling circuits and [sized headers](docs/physics-models.md#sized-round-tube-headers), balanced to one outlet pressure |
| Air and fans | Uneven inlet air, [fan curves](docs/physics-models.md#fan-and-system-operating-point), and a built-in 3D flow solver for the [cabinet](docs/physics-models.md#calculated-cabinet-airflow) with fans in front of the coil or on top |
| Design studies | Parameter sweeps, sampled studies and a genetic search with limits, manufacturing rules, mass and cost |
| Output | Profiles along each circuit, a 3D view, reports in HTML and XLSX, data in CSV and JSON, and the coil geometry as a STEP file |

A model that is used outside its published data range lists every such value in the results. You can also switch this off, and the rating then stops. [Applicability modes](docs/physics-models.md#correlation-applicability-and-extrapolation)

## Install on Windows

Run the installer `ThermoCoil-Studio-1.0.0-x64-Setup.exe`, or extract the portable archive `ThermoCoil-Studio-1.0.0-x64-Portable.zip`. Both hold the desktop app, the command-line program, the examples and native CoolProp. The installer is not code-signed, so Windows may show a warning. [Windows guide](docs/windows.md)

## First rating

1. Open an entry of the **Examples** menu, for example **R410A condenser · predicted airside**.
2. Press **Run rating**. **Results** shows the duty, the outlet states, the pressure losses and the profiles.
3. Change the coil on **Geometry**, **Circuitry**, **Tube fluid** and **Airside**, and rate it again. **Simulation setup** picks the models from the coil type and the duty, or says what to change.

Press **New** for a blank round-tube or microchannel project. The [user manual](docs/user-manual.md) explains every page.

## Examples

The `examples` folder has 57 projects. All are illustrative: they show what the program does and hold no measured data.

| Type | Projects |
| --- | --- |
| Condensers | [R134a](examples/dry-r134a-staggered-condenser.thermocoil.json) · [R32](examples/dry-r32-staggered-condenser.thermocoil.json) · [R410A](examples/dry-r410a-staggered-condenser.thermocoil.json) · [inner-grooved tubes](examples/grooved-r410a-condenser.thermocoil.json) · [herringbone fins](examples/dry-herringbone-r410a.thermocoil.json) · [two segments in a V](examples/dry-r134a-condenser-v-pair.thermocoil.json) · [sized headers](examples/dry-r134a-condenser-headers.thermocoil.json) |
| Condensers with fans | [Fan curve](examples/dry-r32-condenser-fan.thermocoil.json) · [cabinet, fan in front](examples/r410a-front-fan-cabinet.thermocoil.json) · [U-shaped coil in a cabinet, fan on top](examples/r410a-top-fan-cabinet.thermocoil.json) |
| Evaporators | [R32](examples/r32-full-evaporator.thermocoil.json) · [R410A, wet](examples/r410a-wet-full-evaporator.thermocoil.json) · [R410A, wet, inner-grooved tubes](examples/grooved-r410a-wet-evaporator.thermocoil.json) · [R134a, high vapor quality](examples/dry-r134a-evaporator.thermocoil.json) |
| Water coils | [Hot water](examples/dry-predicted-airside.thermocoil.json) · [chilled water, fully wet](examples/wet-predicted-airside.thermocoil.json) · [chilled water, partly wet](examples/wet-partly-predicted-airside.thermocoil.json) · [parallel circuits in uneven air](examples/balanced-circuits.thermocoil.json) · [with a fan](examples/wet-fan-system.thermocoil.json) |
| Microchannels | [R32 condenser](examples/r32-full-microchannel-condenser.thermocoil.json) · [R410A evaporator](examples/r410a-subcooled-microchannel-evaporator.thermocoil.json) · [R410A, wet louvers](examples/r410a-predicted-wet-louver.thermocoil.json) · [hot water](examples/dry-louvered-microchannel.thermocoil.json) · [uneven flow in the headers](examples/dry-microchannel-distributed-headers.thermocoil.json) |

The R32 and R410A evaporators need native CoolProp. The other examples use embedded property tables.

## Command line

```powershell
thermocoil rate examples/dry-r410a-staggered-condenser.thermocoil.json --html report.html --xlsx report.xlsx
thermocoil mesh examples/dry-r410a-staggered-condenser.thermocoil.json --segments 8,16,32,64
thermocoil inspect examples/dry-r410a-staggered-condenser.thermocoil.json
thermocoil step examples/dry-r410a-staggered-condenser.thermocoil.json coil.step
```

| Command | What it does |
| --- | --- |
| `rate`, `inspect`, `mesh` | Rate a project, check its inputs, compare finer meshes |
| `example`, `study-example` | Write an illustrative project or study |
| `study` | Run or continue a [design study](docs/design-studies.md) |
| `step`, `import-workbook` | Export the geometry, restore a project from an XLSX report |
| `experiment-import`, `validate`, `calibrate` | Compare ratings with [measured data](docs/experimental-validation.md) |
| `condenser-friction`, `port-condensation`, `port-section`, `validate-port-sections`, `header-distribution` | Evaluate single models and compare them with tests |
| `fluids`, `materials` | List the refrigerants of native CoolProp and the material catalog |

`thermocoil help` lists all options.

## Build from source

You need Rust 1.92 or later and the build tools of your target.

```powershell
cargo build --release --workspace --locked
cargo run --release --locked -p thermocoil-ui
cargo run --release --locked -p thermocoil-cli -- rate examples/dry-hot-water.thermocoil.json
```

- **Windows, MSVC toolchain:** install the Visual Studio C++ Build Tools and the Windows SDK.
- **Windows, GNU toolchain:** use a complete MinGW-w64 toolchain. If you have only the linker that rustup installs, run `. .\tools\windows-gnu-env.ps1` in PowerShell first. It builds a stand-in for `dlltool` and links with the bundled LLD.
- **Linux:** the desktop app uses X11 or Xwayland and the SQLite library of the system. Version 1.0.0 has been tested on Windows only.

**Native CoolProp.** The repository does not include it. Water, R134a, R32 and R410A condensers work with the embedded tables. For everything else, get the x64 shared library of [CoolProp 8.0.0](https://sourceforge.net/projects/coolprop/files/CoolProp/8.0.0/shared_library/). Set `THERMOCOIL_COOLPROP` to its absolute path, or put it with its runtime DLLs into `runtime\coolprop` beside the program. The ignored folder `native\coolprop` serves the same purpose for `tools\windows-gnu-env.ps1`.

**Tests.** `cargo test --workspace --locked` runs the tests that need no native CoolProp. With `THERMOCOIL_COOLPROP` set, `cargo test --workspace --locked -- --include-ignored` runs all of them.

**Packages.** `tools\build-windows-package.ps1` builds the installer and the portable archive. [How to build them](docs/windows.md#build-the-packages)

## Documentation

- [User manual](docs/user-manual.md), [Windows guide](docs/windows.md) and [project format](docs/project-format.md)
- [Physics models](docs/physics-models.md), [governing equations](docs/governing-equations.md), [correlations](docs/correlations.md), [geometry definitions](docs/geometry-definitions.md) and [references](docs/references.md)
- [Verification and validation](docs/validation.md), [known limitations](docs/known-limitations.md) and [benchmarks](docs/benchmarks.md)
- [Design studies](docs/design-studies.md) and [comparison with measurements](docs/experimental-validation.md)
- [Architecture](docs/architecture.md), [roadmap](docs/roadmap.md), [changelog](CHANGELOG.md) and [development guidance](AGENTS.md)

## License

Copyright 2026 Mohammad Ashraful Alam Shiplu. ThermoCoil Studio is licensed under the [Apache License 2.0](LICENSE). See [NOTICE](NOTICE) and the [third-party notices](THIRD-PARTY-NOTICES.md) for bundled components and data.