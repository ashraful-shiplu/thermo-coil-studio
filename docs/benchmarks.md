# Benchmarks

Run times of version 1.0.0 on Windows 11 Pro x64 with an Intel Xeon E-2136 (6 cores, 12 threads), built with Rust 1.100.1 and the GNU toolchain (release profile, thin LTO). No other demanding program was running. The coils are illustrative, except in the Saglia and Taylor campaigns. The times say nothing about accuracy. [What has been verified](validation.md)

## Complete ratings

The command-line program from start to finish: it reads the project, loads the properties, rates the coil and writes the result as JSON. Each value is the median of five runs after a first one, for the cabinets of three, and for the fine grids the faster of two.

| Coil | Time (s) | Range (s) |
| --- | ---: | ---: |
| R410A condenser, 24 tubes, embedded property table | 0.03 | 0.02–0.03 |
| Hot-water coil, 24 tubes | 0.02 | 0.02–0.02 |
| R410A evaporator with condensation from the air, native CoolProp | 1.12 | 1.11–1.13 |
| Large R410A condenser, circuits with the air | 1.66 | 1.63–1.66 |
| Large R410A condenser, circuits against the air | 4.37 | 4.31–4.42 |
| Condenser in a cabinet, fan in front, coarse grid | 1.91 | 1.86–1.96 |
| Condenser in a cabinet, fan in front, normal grid | 4.91 | 4.82–4.96 |
| Condenser in a cabinet, fan in front, fine grid | 16.0 | 16.0–16.3 |
| U-shaped condenser in a cabinet, fan on top, coarse grid | 1.84 | 1.79–1.90 |
| U-shaped condenser in a cabinet, fan on top, normal grid | 4.85 | 4.84–4.90 |
| U-shaped condenser in a cabinet, fan on top, fine grid | 27.9 | 27.9–28.7 |

The large condenser has 156 plain-fin tubes in three rows and 12 circuits of two lengths, native CoolProp and 8 cells per tube. Circuits against the air take longer, because the rows then depend on each other. Circuits that share no tube position are rated on separate processor cores. In a cabinet the airflow takes most of the time. One solution of it was enough in all six cases.

## Single ratings

One rating inside a running program, without start, files and reports. These cases use the embedded property tables.

| Coil | Cells | Median |
| --- | ---: | ---: |
| Hot water, entered air film | 384 | 5.25 ms |
| Hot water, predicted air film | 384 | 4.93 ms |
| Hot water, herringbone fins | 384 | 5.24 ms |
| Hot water, parallel circuits in uneven air | 384 | 11.9 ms |
| Chilled water, bare tubes, partly wet | 384 | 104 ms |
| Chilled water, plain fins, partly wet | 384 | 622 ms |
| Chilled water, predicted film, fully wet | 384 | 246 ms |
| Chilled water, predicted film, partly wet | 384 | 3.36 s |
| R134a condenser, entered air film | 384 | 7.89 ms |
| R32 condenser, entered air film | 384 | 7.88 ms |
| R410A condenser, entered air film | 384 | 6.04 ms |
| R32 condenser, predicted air film | 384 | 6.97 ms |
| R410A condenser, predicted air film | 384 | 5.37 ms |
| R32 condenser, herringbone fins | 384 | 6.25 ms |
| R410A condenser, herringbone fins | 384 | 5.70 ms |
| R134a condensing section | 384 | 8.95 ms |
| R134a low-flow condenser | 64 | 767 µs |
| R134a stratified condensing section | 64 | 1.03 ms |
| R134a boiling section | 384 | 8.11 ms |
| R134a evaporator from high quality | 384 | 6.45 ms |
| Microchannel condenser, R32 | 192 | 2.83 ms |
| Microchannel condenser, R410A | 192 | 2.47 ms |
| Microchannel with water, two passes | 192 | 2.03 ms |
| Microchannel with water, louvered fins, two passes | 192 | 5.63 ms |
| Microchannel with water, distributed headers | 192 | 66.6 ms |
| Microchannel with water, distributed headers, discharge at the same end | 192 | 45.8 ms |

## Fans

A fan curve needs several ratings of the coil to find the airflow. The last column is one rating at the airflow found.

| Coil | With the fan curve | At a given airflow |
| --- | ---: | ---: |
| Water coil with a fan curve | 19.7 ms | 4.93 ms |
| Fully wet water coil with a fan curve | 652 ms | 226 ms |
| R32 condenser with a fan curve, plain fins | 20.6 ms | – |
| R410A condenser with a fan curve, herringbone fins | 17.2 ms | – |
| Water coil with a fan curve, native humid air, 4 cells per leg | 55.1 ms | – |

## Studies, campaigns and reports

| Task | Median |
| --- | ---: |
| Design study, 64 designs of a water coil, one worker | 340 ms |
| Design study, 64 designs of a water coil, four workers | 93.0 ms |
| Design study, 20 designs and finer meshes of the best, four workers | 172 ms |
| Comparison of 32 cases with their reference values | 82.3 ms |
| Calibration on 12 cases and check on four others | 934 ms |
| Saglia dry campaign, seven tests | 66.1 ms |
| Saglia wet campaign, four tests | 6.51 s |
| Taylor Coil C, one test | 71.7 ms |
| Hot water with native CoolProp on both sides, 4 cells per leg | 1.16 s |
| XLSX workbook of 12,288 segments | 250 ms |
| HTML report of 12,288 segments | 4.11 ms |
| 3D scene of a coil with 70,597 tubes | 184 µs |

The calibration rates its 12 cases 28 times. The workbook and the report include writing the file.

## Single models

| Calculation | Median |
| --- | ---: |
| One water state from the embedded table | 69.7 ns |
| Friction of a condenser tube at one state | 630 ns |
| Condensation in a rectangular port at one state, R32 / R410A | 1.25 µs / 1.25 µs |
| The same with the second friction model | 1.84 µs / 1.84 µs |
| The same with the wall film at a given temperature difference | 2.13 µs / 2.14 µs |
| The same with the wall film at a given heat flux | 2.53 µs / 2.54 µs |
| Port section with 128 cells | 681 µs / 680 µs |
| Port test campaign, two tests with 256 cells in all | 1.36 ms |
| Port test campaign with both friction models | 2.35 ms |
| 128 humid-air states from native CoolProp | 73.5 ms |

## Run them

```powershell
. .\tools\windows-gnu-env.ps1
cargo bench -p thermocoil-solver
cargo bench -p thermocoil-io
```

`--bench` picks one file, for example `cargo bench -p thermocoil-solver --bench dry_rating`. The native property benchmark needs `THERMOCOIL_COOLPROP`. The values above were taken with `-- --sample-size 20 --warm-up-time 1 --measurement-time 2`.
