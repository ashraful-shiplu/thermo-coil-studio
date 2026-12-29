# Windows guide

## Install or run from a folder

Run `ThermoCoil-Studio-1.0.0-x64-Setup.exe` for an installation for your user account. Open **ThermoCoil Studio** from Start. The installer adds the desktop app, the command-line program, the examples and the documentation under `%LOCALAPPDATA%\Programs\ThermoCoil Studio`. It replaces an installed version and keeps your projects.

To use the portable edition, extract the whole archive `ThermoCoil-Studio-1.0.0-x64-Portable.zip` and open `thermocoil-studio.exe` in its `ThermoCoil Studio` folder. `thermocoil.exe` in the same folder is the command-line program.

The checksum file lists the SHA-256 of both downloads. The installer is not code-signed, so Windows may show a SmartScreen warning when you start it.

The app draws with Direct3D 12. If the window stays empty, open **ThermoCoil Studio (Compatibility)** from Start or run `thermocoil-studio.exe --glow`. This mode uses OpenGL and supports editing, ratings and 2D charts, but not the 3D view. The environment variable `THERMOCOIL_USE_GLOW=1` does the same, and `WGPU_BACKEND` selects another graphics interface for the 3D view.

Remove the program under **Settings → Apps → Installed apps**. Save your projects in a folder of your own. The material catalog stays at `%LOCALAPPDATA%\ThermoCoilStudio\materials.sqlite`.

## First rating

Open an entry of the **Examples** menu and press **Run rating**. Use **Save as** to keep a copy of an example or a draft.

- **Refrigerant coils** has condensers for R134a, R32 and R410A, with fans, cabinets and inner-grooved tubes, evaporators from subcooled liquid to superheated vapor, and microchannels. The condensers use embedded property tables, and the R32 and R410A evaporators native CoolProp.
- **Water coils** has dry, partly wet and fully wet coils, parallel circuits in uneven air, and flat-tube coils with several passes or uneven flow in the headers.

Each project opens as its file in the `examples` folder describes it. For most of them the app keeps choosing the models while you change the coil. [Nine](validation.md#saved-projects-that-follow-your-changes) keep their own models until you press **Select models automatically** in **Simulation setup**. The `examples` folder has more projects for **Open**, such as a saturated microchannel section and a wet louvered slab.

For a coil of your own, press **New** and choose round tubes or microchannels. Choose the coil type and the duty in **Simulation setup**. The app picks the models and the air film, or explains what to change. [Selection rules](physics-models.md#duty-based-model-selection) · [User manual](user-manual.md) · [Known limitations](known-limitations.md)

## Graphics and CoolProp

**Setup** shows the graphics interface and the path of CoolProp, and **Check CoolProp** evaluates R32, R410A, water and humid air. The packages hold native CoolProp in `runtime\coolprop`, where the app finds it by itself. To use another library, enter its absolute path in **Setup** or set `THERMOCOIL_COOLPROP`, and keep its runtime DLLs in the same folder. Use only a library that you trust.

In **Tube fluid**, choose **CoolProp HEOS** for the refrigerant catalog, the blend editor and the inlet check. [What was checked](validation.md#saturated-boiling-and-custom-mixtures)

## Command line

Run the command-line program from the program folder:

```powershell
.\thermocoil.exe rate .\examples\dry-r410a-staggered-condenser.thermocoil.json
.\thermocoil.exe help
```

Single models can be compared with test data without a coil: the friction of a condenser tube, condensation in rectangular ports, and the take-off of liquid and vapor in a vertical R410A header. [Friction](validation.md#low-flow-condenser-pressure-loss-diagnostic) · [Ports](validation.md#wall-dependent-rectangular-port-film) · [Test sections](validation.md#axial-rectangular-port-condensation) · [Campaigns](experimental-validation.md#matched-rectangular-multiport-tests)

## Check the installation

Use a standard user account on a Windows x64 computer. Compare the downloads with the checksum file with `Get-FileHash -Algorithm SHA256`. These examples need no native CoolProp:

| Example | Heat to air | Tube pressure loss | Air pressure loss |
| --- | ---: | ---: | ---: |
| **R32 condenser · predicted airside** | 5.78 kW | 56.7 kPa | 16.2 Pa |
| **R410A condenser · predicted airside** | 4.16 kW | 20.2 kPa | 41.0 Pa |
| **Hot water · dry plain fin**, also with the **Compatibility** shortcut | 4.42 kW | | |

[Reference ratings](validation.md#staggered-refrigerant-condensers). When you report a problem, name the Windows build, the graphics card shown in **Setup**, the warning and the exact step.

## Build the packages

Build both programs first. With only the linker that rustup installs, run `. .\tools\windows-gnu-env.ps1` before cargo. [Requirements](../README.md#build-from-source)

```powershell
cargo build --locked --release --workspace --bins
powershell -File .\tools\build-windows-package.ps1 -IsccPath 'C:\Program Files (x86)\Inno Setup 6\ISCC.exe'
```

The script works in Windows PowerShell 5.1 and PowerShell 7 and needs the command-line compiler of Inno Setup 6. It writes the installer, the portable archive and the checksum file to `target\windows-1.0.0`. `-ReleaseBinDir` and `-OutputDir` select other folders.

To include CoolProp, pass `-CoolPropRuntimeDir` with the absolute path of a folder that holds the x64 library, its runtime DLLs and a `licenses` folder. [Files in the packages](../THIRD-PARTY-NOTICES.md#coolprop-in-the-windows-packages) · [Inno Setup compiler](https://jrsoftware.org/inno-setup/documentation/topic_compilercmdline.htm)