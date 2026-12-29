# Changelog

## 1.0.0 – 28 December 2026

First public release.

- **Coils.** Ratings of fin-and-tube and microchannel condensers for R134a, R32 and R410A, of R32, R410A and R134a evaporators, and of water coils, dry or with condensation from the air.
- **Air side.** Air films for plain, herringbone, louvered and slit fins from the geometry and the airflow, and air pressure losses for many of them. Uneven inlet air.
- **Layout.** Smooth and inner-grooved tubes, up to 64 parallel circuits, Y-joints, subcooling circuits, sized headers, bent coils, rows of different length and two coil segments.
- **Fans.** Fan curves with external resistance, and a calculated 3D airflow through the cabinet.
- **Model selection.** The app picks the models from the coil type and the duty. Every value outside a published data range is listed with the result.
- **Design studies.** Sweeps, sampled studies and a genetic search with limits, manufacturing rules, mass and cost.
- **Output.** Reports in HTML and XLSX, data in CSV and JSON, and the coil geometry as a STEP file.
- **Properties.** Embedded tables made with CoolProp 8.0.0, and native CoolProp for other states, fluids and blends.
- **Command line.** The same ratings and studies without a window, mesh studies, and comparison with measured data.

[What has been verified](docs/validation.md) · [Known limitations](docs/known-limitations.md)