# Taylor Coil C dry campaign

Creed Taylor tested a dry two-row staggered plain-fin water coil at Georgia Tech. Tables 3.1 and 3.2 give a nominal 18 × 18 in face, 18 tubes per row, six circuits of three tubes per row, 0.375 in tube OD, 1 in transverse pitch, 0.77 in row pitch, and 21 fins per inch at 0.005 in thickness. Figure 1.4 and the heat-transfer reduction in Chapter IV describe the water proceeding across rows against the air. The schematic depicts the four-row family. [Thesis and Appendix I](https://hdl.handle.net/1853/4890) · [Institutional PDF](https://repository.gatech.edu/server/api/core/bitstreams/5ea185e9-01a0-4dce-98bf-68b952dc6de9/content#page=120)

## Measurement window

The snapshot uses one operating condition from Coil C. It averages the 30 one-minute records numbered 19–48 in Appendix I on May 10, 2004. Each inlet, outlet and flow value is averaged over the same window. The duty reference is the reported air-side column, with heat to air positive. The pressure reference is the recorded air differential across the coil, 0.44 in H₂O. The room barometer, 29.17 in Hg or about 98.781 kPa absolute, approximates the inlet static pressure. The reported 59% RH supplies inlet humidity. The air flow column is treated as total moist-air mass and converted to dry-air mass using the inlet humidity ratio.

| Comparison quantity | Mean of published records in SI |
| --- | ---: |
| Heat to air | 7,367.33 W |
| Air outlet temperature | 309.3204 K |
| Water outlet temperature | 315.7352 K |
| Air pressure loss across the specimen | 109.5991 Pa |

Table 3.3 reports instrument accuracies, including ±0.002 in H₂O (about 0.50 Pa) for the coil air differential. The printed difference values have 0.01 in H₂O resolution. The snapshot leaves per-observation standard uncertainty empty because the publication gives no combined standard uncertainty for these aggregate comparisons. The minute records are correlated samples of one operating condition.

## Reconstruction assumptions

Each circuit uses three hairpins, six straight legs. Hairpins join tubes 1–2, 3–4, … of one row at the far end, and U-joints link them at the header end. In each block of six tube positions, one circuit takes two downstream hairpins and one upstream, and its neighbour one downstream and two upstream. The published three tubes per row and circuit imply return bends across the rows, which same-row hairpins cannot reproduce. The precise two-row route is reconstructed from the published circuit count and direction. The flat fin model uses a 39.116 mm nominal pack depth, catalog metals and a rectangular edge approximation for the tested rippled fin edges. The model assumes 8.509 mm tube ID, smooth tubes, 200 kPa absolute water inlet pressure, and zero included connector loss. The ideal junctions omit header losses and the model omits hydrostatic changes in the vertical legs. The water pressure differential is excluded from the comparison because the hydraulic details and exact measurement boundaries are unavailable.

Airside film and core pressure loss use the original dry multirow Wang equations and model geometry. The correlation predates the measured specimen. The pressure output represents core faces, while the source reports its instrument differential across the installed coil. The archive records the experimental observations and labels the overall scope as a reconstructed coil. A fully specified comparison would need the as-built route, bore, edge geometry, water pressure and matching measurement uncertainty. [Wang, Chi and Chang (2000)](https://doi.org/10.1016/S0017-9310(99)00333-6) · [Numerical comparison](validation.md#dry-cross-counterflow-circuitry-and-taylor-coil-c)

## Reproduce

```powershell
python tools/build_taylor_2004_campaign.py
thermocoil validate examples/validation/taylor-2004/dry.json --json taylor-results.json --csv taylor-results.csv
$campaign = Get-Content examples/validation/taylor-2004/dry.json -Raw | ConvertFrom-Json
$campaign.cases[0].project | ConvertTo-Json -Depth 20 | Set-Content -Encoding utf8 taylor-coil.thermocoil.json
thermocoil rate taylor-coil.thermocoil.json --json taylor-rating.json
thermocoil mesh taylor-coil.thermocoil.json --segments 4,8,16,32,64,128
```

The campaign file records the measured quantities and scope. Load the extracted project through **Open** for the circuit grid, branch profiles and thermal convergence diagnostics in **Results**. [Campaign snapshot](../examples/validation/taylor-2004/dry.json)
