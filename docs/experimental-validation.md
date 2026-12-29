# Experimental validation and calibration

A campaign groups test records from one documented acquisition effort. Each test combines a schema 1 project with separately recorded observations. The project supplies specimen geometry and circuitry, fluid identity, measured inlet states, mass flows and solver settings. The observations keep the measured outlet or performance quantities separate from the model inputs. Express all values in SI, including absolute pressures in pascals. Use positive heat duty from the tube fluid to air and pressure loss as inlet minus outlet.

Use the optional campaign `scope` to disclose what is being compared. `component` records a specific part or mechanism, `reconstructed_coil` records a whole-coil comparison with modeling assumptions for unreported inputs, and `whole_coil` records a specimen and run with sufficiently documented conditions for the quantities under test. State the assumptions and uncertainty basis in the protocol and case notes. [First published campaign](saglia-2018-campaign.md)

## Prepare and import data

Create a campaign JSON with `id`, `evidence`, `source` and `protocol`. Use `experimental` for traceable measurements, `analytical` for closed-form references or `illustrative` for simulated verification fixtures. Record the laboratory or publication, the test procedure, data reduction, instruments and uncertainty basis as applicable. Use a distinct campaign ID for each independent acquisition. `source_record` should identify the precise test, table row or run record in that source.

The importer accepts a UTF-8 CSV or an Excel XLSX workbook with a worksheet named `Measurements`. Start at A1 and put these headers in this order.

```text
test_id,source_record,regime,project,metric,measured,standard_uncertainty,notes
```

Use one row per observation. For several observations of one test, repeat its test ID, source record, regime, project and notes with a different metric. Use literal cells in XLSX and text for identifiers and paths. Paste verified values from any workbook formulas. Put each referenced project in the same directory as the table or a subdirectory. Use a relative path from the table. An imported dataset JSON embeds those projects, so subsequent analyses use the same inputs even if the source projects change. The importer supports up to 512 tests per campaign. [Analytical example tables and metadata](../examples/validation/fit.csv) · [Independent analytical example](../examples/validation/holdout.csv)

| Metric key | SI or comparison basis |
| --- | --- |
| `heat_to_air_w` | Signed coil duty in W |
| `sensible_heat_to_air_w` | Signed sensible contribution to coil duty in W |
| `dry_effective_air_film_w_m2k` | Dry effective external conductance divided by total external area in W/(m²·K) for round coils |
| `tube_pressure_loss_pa` | Tube-side inlet minus outlet absolute pressure in Pa |
| `tube_straight_friction_loss_pa` | Friction integrated over the straight portions of a serial round-tube path, in Pa |
| `tube_acceleration_pressure_change_pa` | Signed acceleration change along a serial round-tube path, in Pa |
| `air_pressure_loss_pa` | Predicted core air static pressure loss in Pa when the selected model supplies it |
| `fluid_outlet_temperature_k` | Tube-fluid bulk outlet temperature in K |
| `fluid_outlet_pressure_pa_absolute` | Tube-fluid outlet pressure in Pa absolute |
| `fluid_outlet_enthalpy_j_kg` | Tube-fluid outlet enthalpy in J/kg, using the same property reference state |
| `air_outlet_temperature_k` | Mixed outlet air dry-bulb temperature in K |
| `air_outlet_humidity_ratio_kg_kgda` | Mixed outlet kg water vapor per kg dry air |
| `condensate_kg_s` | Drained mass in kg/s, including zero in verified dry operation |
| `straight_tube_inventory_kg` | Fluid inventory in the modeled straight passages in kg |
| `total_charge_kg` | Whole-system charge in kg, retained as an observation with no corresponding prediction |
| `dry_air_mass_flow_kg_s` | Inlet dry-air mass flow, including the resolved flow for a fan/system rating |
| `inlet_air_volume_flow_m3_s` | Actual inlet volume flow at the modeled conditions, including the resolved fan flow |

Add a strictly positive standard uncertainty in the same units as the observation when available. Report a coverage factor in the protocol if converting published expanded uncertainty to a standard uncertainty. Leave the column blank when the source does not support a standard uncertainty.

Use the pressure component metrics when an experiment reports how it separated total tube pressure loss. Match the measurement span to the modeled serial path and preserve any signed acceleration recovery. Include the data-reduction assumptions in the campaign protocol. For a parallel circuit or multiport model the component predictions are unavailable. [Straight-friction diagnostic and comparison](validation.md#low-flow-condenser-pressure-loss-diagnostic)

## Compare and calibrate

```powershell
thermocoil experiment-import examples/validation/fit.csv examples/validation/fit-campaign.json fit.json
thermocoil experiment-import examples/validation/holdout.csv examples/validation/holdout-campaign.json independent.json
thermocoil validate independent.json --json comparison.json --csv comparison.csv
thermocoil calibrate fit.json independent.json examples/validation/settings.json --json fit-results.json --csv fit-results.csv
```

These are command-line tasks; the desktop app has no page for them. The summary groups performance by declared operating regime and the active model. The JSON report retains the input snapshots, provenance and summaries, and the CSV lists individual comparisons.

For a dry coil duty and air pressure comparison, run `thermocoil validate` on the Taylor Coil C snapshot `examples/validation/taylor-2004/dry.json`. Its input project is embedded alongside the measurements. The published minute samples are aggregated as one operating condition from one specimen. [Taylor observations and conditions](taylor-2004-campaign.md)

To compare airside models on the same records, add `--compare-airside` to `validate` with one of `prescribed`, `wang-dry`, `wang-herringbone-dry`, `wang-louver-dry`, `nasuta-slit-dry`, `wang-slit-dry`, `wang-wet` or `pirompugd-partly-wet`. Projects with staggered fins can compare a prescribed bank-average film with the published correlations for their fins, each within its own range. The partly wet model supplies thermal and condensate predictions. Use an independently determined prescribed film for experimental comparisons. The paired report retains each model's coverage count and reasons for inapplicable cases.

The signed residual is prediction minus observation. The report provides mean bias, MAE, RMSE, maximum absolute error and MAPE. An optional tolerances JSON contains an array of objects with `metric`, `absolute`, `relative` and optional `percentage_floor`. The tolerance criterion is `|residual| ≤ absolute + relative × |observation|`. Relative errors divide by the absolute observation and omit zero values and values at or below the floor. Missing or failed predictions count in total coverage and are excluded from error statistics. Coverage against reported standard uncertainty and a specified tolerance is recorded separately. Formal prediction intervals require suitable replication, input uncertainty and an error model.

Calibration fits one factor per run. `prescribed_air_film` multiplies the prescribed air film and fits signed duty. `serial_round_bend_loss` multiplies the specified return K and fits tube pressure loss for a dry serial round path with returns and positive baseline K. Other coefficients, geometry and measured inlet conditions stay fixed. Inputs remain subject to the selected solver's normal applicability checks. Supply positive `lower` and `upper` bounds enclosing the baseline multiplier of 1, a defensible `bounds_basis` and `multiplier_tolerance`. The `uncertainty_weighted` setting requires a positive standard uncertainty for every calibration observation of the target quantity. The objective is RMSE of the residuals or of residuals divided by the specified uncertainties.

Each multiplier trial runs the rating solver on at least two calibration targets. The search scans the bounds and the baseline, then refines near the best sampled point by golden-section search. The report includes the sampled objective, the final search width, and whether the selected multiplier reached a bound. A flat objective or an invalid calibration rating returns a diagnostic. The independent campaign is rerated at unity and at the fixed fitted multiplier after the fit. Its observations do not enter the objective. Confirm experimental independence from the documented protocols and source records before interpreting transfer accuracy. [NIST weighted least squares](https://www.itl.nist.gov/div898/handbook/pmd/section4/pmd452.htm) · [Kiefer's search method](https://doi.org/10.1090/S0002-9939-1953-0055639-3)

## Analytical verification case

The included references use four 0.5 m round legs, three returns, equal 313 K inlet temperatures and laminar water at 300 kPa absolute. The pressure reference is the sum of Hagen–Poiseuille friction, `128 μ L (ṁ/ρ)/(π D⁴)`, and the specified return losses, `3 K (ṁ/A)²/(2ρ)`. Use total straight length `L = 2 m`, ID `D = 0.008 m`, `ρ = 992.3608403281 kg/m³` and `μ = 0.00065459813163582 Pa·s` from the embedded inlet table row. The reference uses `K = 2.0` per return, giving a multiplier of 1.25 on the project assumption of 1.6. The pressure references assume constant properties. The full solver flashes along the calculated pressure path. The supplied uncertainty weights are analytical test inputs. [Numerical results](validation.md#experimental-validation-and-calibration)

## Matched rectangular multiport tests

Use the `thermocoil-port-validation/1` JSON format for an R32 or R410A specimen with identical equally fed straight rectangular ports. The campaign identifies the data source, evidence type and protocol. Each case identifies its source record and supplies the port count and geometry, total refrigerant mass flow, inlet absolute pressure and vapor mass quality, and ordered cooling zones. Each zone has a positive length and uniform positive heat flux based on the internal wetted area. Specify the cell count for each zone. The combined mesh supports up to 4096 cells per test, and a dataset supports up to 512 tests.

Use observations from the same operating record and the same test-section span. The pressure comparison uses straight passage loss, so the observed outlet pressure must be on a basis that excludes upstream and downstream hardware losses. Report how heat flux, pressures, qualities, the internal area basis and any effective film were obtained. Specify `independent` for an outlet quality established independently of prescribed heat removal or `derived_from_prescribed_heat` for one calculated from the same heat input. The latter results have a separate summary. The analytical fixture uses independent numerical reference calculations.

Outlet pressure is absolute in Pa. The pressure loss is inlet minus outlet, and a negative value denotes recovery. Optional outlet pressure uncertainty is applied to the residual with the inlet condition held fixed. The optional film observation is in W/(m²·K), defined by total heat divided by the internal-area integral of the saturation-to-inner-wall temperature difference. Use a positive standard uncertainty in the matching units when the source supports one.

```powershell
thermocoil validate-port-sections examples/validation/port-condensation/analytical-multiport-campaign.json --json port-comparison.json
```

Use `--native-coolprop` with `--coolprop <absolute-library-path>` or the existing environment setting to use one native library for both fluids. The JSON result includes the source snapshot, provider and model identifiers, predicted zone outlets, observed values, prediction-minus-observation errors, uncertainty comparisons and per-fluid summaries. Missing predictions remain visible in the coverage counts. When an observed outlet is outside the supported pressure or quality range, the report retains the record and excludes its residuals from summary statistics. If the optional Jige–Koyama evaluation is outside its own envelope, the report preserves the valid hydraulic and Kim–Mudawar comparisons. [Analytical fixture](../examples/validation/port-condensation/analytical-multiport-campaign.json) · [Verified results and available measurements](validation.md#matched-multiport-campaign-workflow)

Add `--compare-jige-friction` to evaluate the narrower Jige–Inoue–Koyama pressure model. The candidate starts at the same inlet and advances through the same cooling zones. It reports predicted pressure and quality by zone, straight friction, signed acceleration and energy and momentum residuals. A case outside the candidate envelope retains its baseline result and records the candidate's failure under `jige_friction`.

`friction_comparison.paired` reports total cases, the number of valid pairs, and the number of observed outlets outside the model envelope. Bias, mean absolute error and root-mean-square error for both correlations use only the valid pairs. The pressure errors are in Pa, and vapor-quality errors use mass fraction. Heat-derived quality remains a distinct metric. A zero pair count leaves its statistics null. [Envelope](physics-models.md#saturated-rectangular-port-condensation-diagnostic) · [Analytical verification](validation.md#paired-axial-friction-comparison)
