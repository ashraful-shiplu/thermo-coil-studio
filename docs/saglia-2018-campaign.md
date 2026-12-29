# Saglia plain-fin coil campaign

The specimen is the untreated aluminum plain-fin sample from Pietro Saglia’s 2018 University of Padua thesis. Chapter 6 provides seven dry airside observations and four dehumidification observations. The coil has four staggered rows, six tubes per row, 117 fins, 0.234 m finned length, 0.155 m fin-pack height and 0.088 m depth. The tube OD and wall are 9.52 mm and 0.711 mm. Tube pitches are 25.0 mm transverse and 21.5 mm longitudinal. Fin pitch and thickness are 2.00 mm and 0.12 mm. [Thesis record](https://hdl.handle.net/20.500.14242/173020) · [Chapter 6, Tables 6.1–6.6](https://www.research.unipd.it/retrieve/e14fb26f-ba16-3de1-e053-1705fe0ac030/Saglia_Pietro_Tesi.pdf#page=89)

## Independent dry airside comparison

Table 6.5 gives the effective external coefficient `hₒηₒ` at seven frontal velocities from 0.82 to 2.71 m/s. It is a measured-data reduction using the log-mean temperature difference, an internal convection model and an external area basis. ThermoCoil predicts the dry film from Wang, Chi and Chang and multiplies it by the model’s overall surface efficiency. This comparison uses no fitted parameters from the specimen. It checks the dry airside coefficient of this bank. [Measured dry observations](../examples/validation/saglia-2018/dry.json) · [Wang, Chi and Chang (2000)](https://doi.org/10.1016/S0017-9310(99)00333-6)

## Wet coil reconstruction

Table 6.3 gives 43 °C air, 250 m³/h inlet air volume flow, 25 °C entering water and 0.050 kg/s water flow. Table 6.6 gives four humidity ratios from 0.030 to 0.053 kg water per kg dry air, and sensible and total cooling duties. The campaign uses those tabulated humidity ratios and converts the duties to signed heat-to-air. The source's total duty reconciles the observed streams with apparatus and drain heat terms. ThermoCoil's total duty is the air-stream enthalpy change. [Measured wet observations](../examples/validation/saglia-2018/wet.json)

The wet reconstruction uses the dry effective film from the source’s Eq. (6.12) at 1.915 m/s and converts it to an unfinned film for the solver's dry-equivalent annulus. The conversion solves the dry radial fin with the modeled collar and material. The mass-transfer ratio `F_L = 0.5` is the separate value calculated in the thesis. The wet duty observations do not enter the selection of either input. The chamber pressures, exact tube path and connector loss coefficients are unavailable in the published campaign summary. The project uses 101325 Pa absolute air, 200000 Pa absolute water, smooth tubing, zero included connector losses and a serial path increasing in air-row order. It uses catalog copper and aluminum properties and a rectangular plate centered on the bank. These assumptions limit conclusions about the whole coil. [Xia et al., heat and mass transfer with non-unit Lewis factor](https://doi.org/10.1016/j.ijthermalsci.2009.04.002)

The uncertainty column remains empty. Table 6.4 describes uncertainty on some stream quantities. It gives no pointwise standard uncertainty for the effective dry film or the exact reconciled total and sensible outputs used in these files. The comparisons retain the published observations and calculation provenance without assigning a tolerance or claiming coverage.

## Reproduce

```powershell
python tools/build_saglia_2018_campaign.py
thermocoil validate examples/validation/saglia-2018/dry.json --json saglia-dry-report.json --csv saglia-dry.csv
thermocoil validate examples/validation/saglia-2018/wet.json --json saglia-wet-report.json --csv saglia-wet.csv
```

The generator records the dry-air mass conversion using the reported frontal area or inlet volume flow and the assumed ambient pressure. Its dry-annulus resistor ladder converts the reported effective coefficient without reading the wet measurements. `thermocoil validate` compares the same snapshots, which record their scope and measurement protocol. [Numerical results](validation.md#published-plain-fin-coil-campaign)
