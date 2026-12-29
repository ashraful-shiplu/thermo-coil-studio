# Third-party notices and data sources

ThermoCoil Studio is licensed under the [Apache License 2.0](LICENSE). This page names the libraries, fonts, published data and runtime files of others that it uses.

## Libraries in the programs

`Cargo.lock` lists the exact version and checksum of every library. The Windows packages contain `THIRD-PARTY-LICENSES.txt` with the license texts of all libraries that are linked into the two programs. `tools/collect-licenses.ps1` writes this file.

| Library | Used for | License |
| --- | --- | --- |
| [eframe and egui](https://github.com/emilk/egui) | Desktop app | MIT or Apache-2.0 |
| [wgpu](https://github.com/gfx-rs/wgpu), [glam](https://github.com/bitshifter/glam-rs), [bytemuck](https://github.com/Lokathor/bytemuck) | 3D view | MIT or Apache-2.0, bytemuck also Zlib |
| [rfd](https://github.com/PolyMeilex/rfd) | Windows file dialogs | MIT |
| [Serde](https://github.com/serde-rs/serde), [clap](https://github.com/clap-rs/clap), [Rayon](https://github.com/rayon-rs/rayon) | Files, command line, parallel ratings | MIT or Apache-2.0 |
| [csv](https://github.com/BurntSushi/rust-csv) | Tables | MIT or Unlicense |
| [zip](https://github.com/zip-rs/zip2), [Calamine](https://github.com/tafia/calamine) | XLSX files | MIT |
| [libloading](https://github.com/nagisa/rust_libloading) | Native CoolProp | ISC |
| [Criterion](https://github.com/criterion-rs/criterion.rs) | Benchmarks only, not in the programs | MIT or Apache-2.0 |

**Fonts.** egui brings its [default fonts](https://github.com/emilk/egui/tree/main/crates/epaint_default_fonts) under the SIL Open Font License 1.1 and the Ubuntu Font Licence 1.0. On Windows the app reads the Segoe fonts of the system when they are present. No Microsoft font is included.

**SQLite.** The material catalog uses the SQLite library of the operating system. [SQLite copyright](https://www.sqlite.org/copyright.html)

**Installer.** The setup program is made with Inno Setup. [Inno Setup license](https://github.com/jrsoftware/issrc/blob/is-6_7_3/license.txt) · [How the packages are built](docs/windows.md#build-the-packages)

## Property tables

The tables in `databases` hold values that were calculated with CoolProp 8.0.0 (HEOS). [CoolProp license](https://github.com/CoolProp/CoolProp/blob/v8.0.0/LICENSE)

| Tables | Script |
| --- | --- |
| Water | `tools/generate_water_table.py` |
| R134a at saturation, 350–600 kPa absolute with `--evaporation` | `tools/generate_r134a_saturation.py` |
| R134a liquid and vapor, low-pressure vapor with `--evaporator` | `tools/generate_r134a_single_phase.py` |
| R32 and R410A at saturation, liquid and vapor | `tools/generate_extended_condenser_tables.py` |

## Published measurements

- **Rectangular ports.** The CSV files in `examples/validation/port-condensation` hold approximate numbers that were read from markers and curves in published figures. The validation notes name the authors, publications and figures, and say how the readings were converted to SI. [Points](docs/validation.md#saturated-rectangular-port-condensation-diagnostic) · [Wall film](docs/validation.md#wall-dependent-rectangular-port-film) · [Friction](docs/validation.md#rectangular-port-straight-friction-candidate)
- **Coils.** The Saglia and Taylor campaigns hold attributed observations from two theses and their documented conversion. [Saglia thesis](https://hdl.handle.net/20.500.14242/173020) · [Taylor thesis](https://hdl.handle.net/1853/4890)
- **CETIAT coil.** The CSV file holds numbers that were transcribed from the manuscript of the authors and converted to SI. [Source and definitions](docs/pardo-2019-coil-observations.md)
- **Materials.** The material records cite the source of their properties.

The other tables in `examples/validation` are analytical and were made to test the software. No REFPROP file and no proprietary data are included.

## CoolProp in the Windows packages

The repository does not contain native CoolProp. The Windows packages include these files with their licenses in `runtime\coolprop`:

- `libCoolProp.dll` from CoolProp JLL 8.0.0+0, under the MIT license. The SHA-256 of the archive is `0aacaff4731ae59e26aed1dbf2cce6b63a65e80b5c5aa8ed2b2029ab815e14c2`. [CoolProp source](https://github.com/CoolProp/CoolProp/releases/tag/v8.0.0) · [Archive and checksum](https://raw.githubusercontent.com/JuliaBinaryWrappers/CoolProp_jll.jl/CoolProp-v8.0.0%2B0/Artifacts.toml)
- `libgcc_s_seh-1.dll`, `libstdc++-6.dll` and `libwinpthread-1.dll` from CompilerSupportLibraries JLL 1.5.7+0, SHA-256 `ae97a9cd4dcb1856e286e98c1c40c1c7e024436980908ee5c0466daffc3452cb`. They are under the GNU GPL v3 with the GCC Runtime Library Exception, and the winpthreads license. [Build and sources](https://github.com/JuliaBinaryWrappers/CompilerSupportLibraries_jll.jl/tree/CompilerSupportLibraries-v1.5.7%2B0) · [GCC source](https://gcc.gnu.org/git.html) · [MinGW-w64 source](https://github.com/mingw-w64/mingw-w64)