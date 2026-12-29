# Verification and validation

This document records how the calculations of ThermoCoil Studio were checked: against published measurements, against independent calculations, and against their own balances and finer meshes. Version 1.0.0 is the first public release. Most checks were made during development, with the build of that time. The bundled examples were rated again for 1.0.0. [Known limitations](known-limitations.md) · [Open items](roadmap.md) · [Benchmarks](benchmarks.md)

**No complete condenser or evaporator rating has been compared with an independent whole-coil test yet.** The whole-coil comparisons so far are two water coils from published theses. The comparisons of films, friction and properties cover single parts of a rating. Treat a predicted duty as a design estimate until a test of a similar coil supports it.

## Comparisons with measurements

| Part | Measured data | Result |
| --- | --- | --- |
| [Dry plain-fin water coil, complete rating](#dry-cross-counterflow-circuitry-and-taylor-coil-c) | Taylor (2004), Coil C, one operating condition | Duty +10.5%, air pressure loss −38.2% |
| [Dry plain-fin film of a coil](#published-plain-fin-coil-campaign) | Saglia (2018), seven airflows | Mean absolute error 16.3% |
| [Wet plain-fin water coil, complete rating](#published-plain-fin-coil-campaign) | Saglia (2018), four humidities | Cooling 17.5% too high on average |
| [Plain-fin film in slow and fast air](#plain-fin-correlation-in-slow-and-fast-air) | Figures of Wang, Chi and Chang (2000), the source of the correlation | Below `Re` 800 about three quarters of the films within 15% |
| [Slit fins, tubes of about 7 mm](#slit-fins-on-tubes-of-about-7-mm-and-larger) | Figure of Wang, Lee and Sheu (2001), the source of the correlation | Mean absolute error 10.0% for the film, 7.6% for the friction |
| [Slit fins, 5.2 mm tubes](#louvered-and-slit-fins-from-their-dimensions) | Nasuta (2017), eight coils, partly used for the fit | Mean absolute error 6.5% for the film of the production coils, 8.1% for the pressure drop |
| [Condensing film with slow vapor](#condensers-with-slow-vapor) | Meyer and Ewim (2018), R134a; Jung, Cho and Park (2004), R410A | Mean absolute error 9.2% at 75 and 100 kg/(m²·s) for R134a, 10.2% for R410A |
| [Friction with slow vapor](#low-flow-condenser-pressure-loss-diagnostic) | Figures of Ewim and Meyer (2019) | Within the range at 50 kg/(m²·s), about twice the upper value at 75 kg/(m²·s) |
| [Inner-grooved tubes](#inner-grooved-tubes) | NISTIR 6095 and 6333; Wang, Chiou and Lu | Condensing film 8.8 to 14.7%, two-phase friction about 10 to 22%, one group of tests 74% |
| [Liquid R410A properties](#condensers-with-slow-vapor) | NIST (2002) | Conductivity −4.4 to +1.2%, viscosity −1.0 to −2.8% |
| [Small rectangular ports](#saturated-rectangular-port-condensation-diagnostic) | Six published studies of R32 and R410A | Friction 7 to 52%, film 19 to 57%, depending on specimen and model |

## Test evidence and commands

The name of an automated test says what it rests on. `analytical_` marks a closed-form result, a balance or a separate calculation, `published_` and `measured_` a comparison with published equations or measured data, and `illustrative_` a made-up case without measurements. Such a case shows that the program does what its model says, not how close the model comes to a real coil.

All 580 tests pass with version 1.0.0 on Windows 11, including those that need native CoolProp 8.0.0. Formatting and Clippy report nothing. From the source folder:

```powershell
. .\tools\windows-gnu-env.ps1
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace -- --include-ignored
```

The commands in this document use `thermocoil`, the command-line program. Run them from the source folder, or give the path of an example.

## Acceptance criteria

Numerical verification covers unit conversions, geometry compared with hand derivations, a reported humid-air state, the Hagen–Poiseuille pressure law, fully developed tube convection, known effectiveness limits, project round trips, property interpolation bounds, and the energy and momentum balance of the solver. A refinement study compares capacity across progressively finer meshes.

A rating is accepted only with a relative energy residual of at most 0.1%, with an absolute tolerance near zero. A serial path conserves mass by construction. For parallel paths the target of the relative mass residual is 0.001%, and the momentum residual of each branch must pass documented absolute and relative tolerances. Representative refinement studies target a final capacity change below 0.5%.

Experimental validation requires independently documented geometry, boundary conditions, measurements and uncertainty. Calibration and validation data have separate identifiers. Each comparison gives the signed bias, the mean absolute error and the root mean square error, and its coverage by geometry and regime. The long-term target is 19 independent data sets.

## Tube rows of different length

Each tube row of a coil can have [a finned length of its own](physics-models.md#tube-rows-of-different-length). Each stretch between two row ends is then rated as a coil of the rows it has, and the air divides so that every stretch has the same pressure ahead of it and behind it. No measured coil with such rows has been compared. This section shows that the calculation does what the model says, not how close the model comes to a real coil. All coils here are illustrative.

**What a shorter row does.** In nine documented examples, the row farthest from the air inlet was cut to 60% of its length:

| Example | Tube rows | Heat (W) | Change | Air pressure loss (Pa) | Mean face velocity (m/s) | Along every row (m/s) | Beside the shorter row (m/s) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| [Water coil](../examples/dry-predicted-airside.thermocoil.json) | 4 | 4,424 → 4,252 | −3.9% | 52.4 → 46.5 | 2.19 | 2.04 | 2.43 |
| [Wet chilled-water coil](../examples/wet-predicted-airside.thermocoil.json) | 4 | 4,621 → 4,437 | −4.0% | 77.8 → 69.8 | 2.28 | 2.13 | 2.51 |
| [R410A condenser](../examples/dry-r410a-staggered-condenser.thermocoil.json) | 3 | 4,162 → 4,084 | −1.9% | 41.0 → 34.6 | 2.77 | 2.53 | 3.14 |
| [R134a evaporator, entered film](../examples/dry-r134a-evaporator.thermocoil.json) | 3 | 4,304 → 3,959 | −8.0% | not given | 13.53 | 12.13 | 15.63 |
| [Wet R410A evaporator](../examples/grooved-r410a-wet-evaporator.thermocoil.json) | 3 | 1,586 → 1,572 | −0.9% | not given | 1.80 | 1.62 | 2.08 |
| [Water coil with a fan](../examples/dry-fan-system.thermocoil.json) | 4 | 4,489 → 4,402 | −1.9% | 54.5 → 50.9 | 2.25 → 2.33 | 2.17 | 2.57 |
| [R32 condenser with a fan](../examples/dry-r32-condenser-fan.thermocoil.json) | 3 | 5,785 → 5,666 | −2.1% | 16.3 → 14.1 | 1.57 → 1.59 | 1.44 | 1.81 |
| [R410A condenser in a cabinet, fan in front](../examples/r410a-front-fan-cabinet.thermocoil.json) | 2 | 8,259 → 7,165 | −13.2% | 15.1 → 11.9 | 1.44 → 1.50 | 1.34 | 1.73 |
| [U-shaped R410A condenser in a cabinet, fan on top](../examples/r410a-top-fan-cabinet.thermocoil.json) | 2 | 18,722 → 16,793 | −10.3% | 13.7 → 11.3 | 1.16 → 1.18 | 0.99 | 1.46 |

The air beside the shorter row is faster, and the air along every row slower than with equal rows. The coil resists the air less, so a fan moves 1.4 to 4.1% more of it. The two cabinets lose the most heat, because their coils have only two rows and the shorter one is a larger part of the surface.

**A last row that gets shorter.** The water coil of the table, with its last row at a part of its length. Heat and pressure loss fall steadily and end at the coil with three rows:

| Last row | 100% | 90% | 70% | 50% | 30% | 10% | 2% | Three rows |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Heat (W) | 4,424 | 4,378 | 4,292 | 4,215 | 4,144 | 4,081 | 4,058 | 4,052 |
| Air pressure loss (Pa) | 52.4 | 50.8 | 47.9 | 45.1 | 42.6 | 40.3 | 39.4 | 39.2 |

**Bent rows.** The R410A condenser of the table was bent to an L, with one bend of 90° and an inner radius of 50 mm. Its rows are 22 mm apart.

- Cut to 900 mm each, the rows end at 865, 900 and 935 mm on the mid-depth line. The heat is 4,153 W and the pressure loss 36.1 Pa. With rows that end flush, it is 4,161 W and 41.0 Pa. Along the last 35 mm the air crosses only one row, at 4.4 m/s. On such short stretches the model is least certain, because it leaves out the air that crosses from one stretch to the next.
- Cut to 935, 900 and 865 mm, the rows end flush. The heat and the pressure loss then agree within 0.01% with those of the bent coil without row lengths.

**Time.** A rating is repeated until the division of the air settles. With the shorter row, the wet chilled-water coil took 0.68 instead of 0.24 s, the wet R410A evaporator 22.8 instead of 9.0 s, and the cabinets 7.2 instead of 5.1 s and 5.7 instead of 4.7 s, on a computer with 12 threads. The other examples of the table took less than 0.05 s.

**Equal rows.** A coil whose rows all have the same length gives the results of a coil without row lengths, in every digit.

| Test | Evidence | Check |
| --- | --- | --- |
| `analytical_equal_row_lengths_leave_a_flat_coil_as_it_was` (solver, row_lengths) | Analytical | A list of equal lengths gives the rating without a list in every digit: three water coils, one of them with circuits, a wet coil, a condenser, and a condenser with a fan. |
| `analytical_each_stretch_works_as_part_of_a_coil_with_its_rows` (solver, row_lengths) | Analytical | The last of four rows at 53%, and so much water that its temperature hardly changes. Each stretch gives the heat of a coil with its rows and face velocity within 0.2%, and its air film and pressure loss within 0.05%. |
| `analytical_a_shorter_last_row_leads_from_four_rows_to_three` (solver, row_lengths) | Analytical | The second table above. With the last row at 2%, heat and pressure loss are within 1% and 2% of three rows. A row end within one fin pitch of the others counts as equal. |
| `illustrative_coils_of_every_kind_stay_in_balance`, `illustrative_native_evaporator_stays_in_balance` (solver, row_lengths) | Illustrative | Eight coils, dry and wet, with one path or circuits, and with plain, louvered or slit fins. The last row or the first one is shorter. The stretches add up to the air and the face of the coil within 10⁻⁹ and to its heat within 10⁻⁶. The segments of each row add up to its tubes, and none lies beyond its end. Where the loss is predicted, all stretches share one pressure within 10⁻⁵. |
| `analytical_acceleration_follows_from_the_mean_narrowest_section` (solver, row_lengths) | Analytical | The free-flow area is the mean of the stretches, and the acceleration loss follows from it by the equation of Kays and London, both by hand within 10⁻⁹. |
| `analytical_air_divides_by_rows_without_a_friction_correlation` (solver, row_lengths) | Analytical | Fins with supplied data. Two rows pass 1.288 times the air of three, by hand within 10⁻⁹. |
| `analytical_one_louvered_row_has_half_the_friction_of_two` (solver, row_lengths) | Analytical | A stretch with one row has half the friction of a coil with two rows at its face velocity, within 0.1%. |
| `analytical_a_face_map_sets_the_air_of_each_stretch` (solver, row_lengths) | Analytical | The first of two tiles gets a quarter of the air. The stretch that covers 60% of this tile gets 15%. |
| `analytical_wet_surface_counts_each_cell_by_its_length` (solver, row_lengths) | Analytical | On bare tubes, the wet part of the surface is its mean over the tube length, by hand within 10⁻⁹. |
| `analytical_finer_cells_settle_the_rating` (solver, row_lengths) | Analytical | With 6, 12 and 24 segments the change of the heat at least halves. The last change is below 0.1%. |
| `analytical_bent_rows_of_one_length_end_in_steps` (solver, row_lengths) | Analytical | The L coil above. The row ends are those by hand within 10⁻¹² m, and flush rows give the coil without row lengths within 0.2%. |
| `illustrative_fan_finds_the_airflow_of_a_coil_with_a_shorter_row`, `illustrative_wet_fan_rating_follows_the_row_ends` (solver, row_lengths) | Illustrative | The operating points of a condenser and a wet coil with a fan. The condenser rated at the airflow found gives the same heat within 10⁻⁶ and the same pressure loss within 10⁻⁵. |
| `analytical_fan_range_keeps_every_stretch_in_its_correlation` (solver, row_lengths) | Analytical | At both ends of the range given for the fan search, every stretch is inside its correlation. 4% below, the stretch with every row is not, and 4% above, the one with fewer rows. |
| `illustrative_cabinet_air_prefers_the_stretch_with_fewer_rows` (solver, row_lengths) | Illustrative | In the cabinet with the fan in front, the air beside the shorter row is more than 1.2 times as fast, and more air passes in total. |
| `illustrative_subcooling_circuits_rate_beside_a_shorter_row`, `illustrative_second_segment_lists_its_own_stretches` (solver, row_lengths) | Illustrative | A shorter row together with subcooling circuits, in the second coil segment only, and in both segments. |
| `illustrative_selection_checks_every_stretch`, `illustrative_published_ranges_hold_for_every_stretch` (solver, row_lengths) | Illustrative | Automatic selection and the published ranges look at each stretch with its rows and its face velocity, and name the one that does not fit. |
| `analytical_a_study_of_the_length_moves_every_row_end_alike` (solver, row_lengths) | Analytical | Each design of a study of the finned length gives the rating of a coil with these row lengths entered, within 10⁻⁹, and pays for the metres of tube it has. |
| `analytical_ratings_find_the_finned_length_of_their_rows` (solver, row_lengths) | Analytical | A project whose finned length does not fit its row lengths is rated with the rows. |
| `analytical_lanes_of_any_width_share_out_every_tile` (solver, face) | Analytical | Face lanes of unequal width take exactly the whole of each map tile. |
| `analytical_parts_of_a_face_share_one_pressure`, `analytical_a_stretch_with_less_loss_passes_more_air`, `analytical_a_stretch_of_a_slab_passes_more_air`, `analytical_stretches_of_the_same_loss_change_nothing` (airflow, checks) | Analytical | Stretches in the cabinet airflow. Where the coil loss is far above all other pressures, the velocities are those by hand within 2%, also on the slabs of a V and in a grid column that a row end divides. |
| `analytical_rows_of_their_own_length_add_up` (core, geometry) | Analytical | A row of half the length has 119 instead of 237 fins. Its areas, metal and volume are those by hand within 10⁻¹⁴. |
| `analytical_flat_rows_divide_the_face_at_their_ends`, `analytical_ends_within_one_fin_pitch_count_as_one`, `analytical_cells_are_shared_in_proportion_to_the_zones`, `analytical_the_outline_steps_at_the_row_ends` (core, rows) | Analytical | The stretches, the common row ends, the segments of each stretch and the outline of flat coils, by hand. |
| `analytical_bent_rows_of_their_developed_lengths_end_flush`, `analytical_row_cells_follow_the_row_around_a_bend` (core, rows), `analytical_own_lengths_and_mid_depth_positions_agree` (core, shape) | Analytical | Bent coils with the air from either side. Rows cut to their developed lengths end flush within 10⁻¹² m. Rows of one length end one row pitch times the turned angle apart. The segments of a row add up to its length. |
| `illustrative_rows_that_cannot_be_rated_are_refused_with_the_reason` (core, rows) | Illustrative | Every refusal that follows from the row lengths, with its reason. |
| `analytical_a_new_finned_length_moves_every_row_end_alike`, `analytical_the_second_segment_resolves_its_own_rows`, `analytical_projects_without_row_lengths_save_unchanged` (core, rows), `analytical_loading_finds_the_finned_length_of_own_rows` (io) | Analytical | The finned length that follows from the rows, in both segments, after a change, and in saved projects and drafts. |
| `analytical_shorter_rows_have_shorter_tubes_and_no_fins_beyond` (core, scene), `analytical_rows_of_different_length_have_their_own_fins_and_bends` (core, solid) | Analytical | In the 3D view and in the STEP bodies, the tubes, hairpins and fins of a row end where the row does, also within a bend. |
| `analytical_report_plan_steps_where_the_rows_end`, `illustrative_reports_list_tube_rows_of_different_length` (io, engineering_reports) | Analytical, illustrative | The plan view, the tables and the worksheets of a coil with a shorter last row. Coils with equal rows get none of them. |
| `illustrative_geometry_page_takes_a_length_for_each_tube_row`, `illustrative_second_segment_takes_row_lengths_of_its_own`, `illustrative_results_page_lists_the_air_between_the_row_ends` (desktop) | Illustrative | Row lengths typed on the **Geometry** page, for both segments, then rated, listed on **Results**, saved and opened again. |
| `analytical_rows_keep_their_lengths_while_their_number_changes`, `analytical_row_ends_follow_the_air_to_the_other_side`, `analytical_a_shorter_row_covers_less_of_the_cabinet_sides` (desktop) | Analytical | Lengths come back when removed rows are added again. The finned length follows the air direction of a cabinet, and the cabinet drawing shows the row ends. |
| `analytical_outline_steps_where_a_row_ends`, `analytical_picking_ends_with_a_shorter_tube`, `analytical_rows_are_named_from_one_at_the_air_inlet` (desktop) | Analytical | The outline, the air inlet and the tubes to click in the drawings of the app, by hand. |
| `analytical_a_study_of_the_length_says_what_becomes_of_the_row_lengths`, `analytical_rows_of_their_own_length_keep_their_number_in_a_study` (desktop) | Analytical | The **Studies** page says how the finned length changes the rows, and does not offer their number. |

**Tests that notice a change.** 60 wrong changes were made, each alone: in the division of the air, in the losses, areas and films of the stretches, in the range of a fan search, in the row ends, and in the drawings, files, reports and pages. With 59 of them at least one test fails. The other one counts tubes beyond the end of a row in the mean air film. It changes no result, because these tubes have no surface.

## Tubes of 12.7 mm after expansion

Tubes grow when they are expanded into the fins. The paper behind the [plain-fin correlation](#plain-fin-correlation-in-slow-and-fast-air), Wang, Chi and Chang (2000), states tube diameters of 6.35 to 12.7 mm. But its Table 1 gives the tubes of 14 of its 74 coils as 13.233 and 13.335 mm. These are probably 12.7 mm tubes after expansion, because the table also gives 9.97 mm for tubes that the text calls 9.52 mm before expansion. So a coil can be entered with its expanded size: the app accepts plain-fin tubes up to 13.34 mm, the largest size of the table rounded up. The airflow range is that of all tubes above 10.1 mm, a collar Reynolds number (Re) of 800 to 7000. On these tubes that is about 0.5 to 4.2 m/s.

**How well it fits these coils.** The correlation was fitted to them as well, so this is no independent check. The 14 coils have one to six rows and fins 1.23 to 8.7 mm apart. Figs. 2 and 3 of the paper show all their tests with one symbol. A test can therefore only be compared with the lowest and the highest value that the correlation gives for any of the 14 coils. In slower air it is less certain for them than the averages of the paper suggest.

- **Films.** Six tests at Re 1250 to 2200, about 0.7 to 1.3 m/s, are 12 to 33% below the lowest calculated film, that of the coil with six rows. So the calculated films are at least 13 to 50% too high for them. On an illustrative coil with six rows, films that low mean that the correlation gives 1.6 to 5.4% too much heat with an assumed condensing film of 5,000 W/(m²·K). The [channel estimate](#plain-fin-channel-film-against-the-wang-correlation) gives 4.4 to 8.2% too much.
- **Friction factors.** At least fourteen tests at Re 850 to 3000, about 0.5 to 1.8 m/s, are 4 to 25% below the lowest calculated value. So the calculated pressure loss is at least 5 to 33% too high for them.
- **Other tests.** Up to Re 7000, the others that can be read are at most 8% outside the calculated films and 14% outside the calculated friction factors.

**Against the channel estimate.** The app uses the [channel estimate](#plain-fin-channel-film-against-the-wang-correlation) outside the range of the correlation. 40 illustrative coils with staggered tubes of 13.233 and 13.335 mm, one to six rows and fins 1.3 to 2.6 mm apart were rated with both. 2,930 of the 6,240 ratings at 0.2 to 8 m/s are inside the range. The heat is that of a rated coil with hot water at 1 m/s, and that of tubes at one temperature with the condensing film. From the estimate to the correlation, the least, the median and the greatest difference are:

| Face velocity (m/s) | Ratings | Air film | Heat with hot water | Heat with condensing film | Pressure loss |
| --- | ---: | --- | --- | --- | --- |
| 0.5 to 2.0 | 1,240 | −83.8%, −28.0%, +22.4% | −10.9%, −2.2%, +7.6% | −12.2%, −5.4%, +10.0% | 1.3 to 146 Pa |
| 2.05 to 3.0 | 800 | −54.4%, −3.0%, +46.9% | −9.3%, −0.6%, +13.0% | −10.9%, −1.3%, +20.2% | 10 to 262 Pa |
| 3.05 to 4.25 | 890 | −40.1%, +8.3%, +75.7% | −7.6%, +1.7%, +17.8% | −9.2%, +4.3%, +30.3% | 20 to 398 Pa |

With the condensing film, 89% of the ratings up to 2 m/s give less heat than the estimate, and 67% of those above 3 m/s give more.

**Size before or after expansion.** The app rated illustrative coils twice, with the tube size before and after expansion. The airflow, the water flow and the wall of 0.5 mm stayed the same. There are 1,400 to 1,500 pairs for each size, with one to six rows, fins 1.3 to 2.6 mm apart and up to 4 m/s. With the size before expansion the results are off by:

| Size before expansion | Size after expansion | Air film | Heat with condensing film | Air pressure loss |
| ---: | ---: | --- | --- | --- |
| 7 mm | 7.3 mm | −1.4% to +3.3% | −1.4% to +1.3% | −3.2% to −0.8% |
| 7.94 mm | 8.38 mm | −3.2% to +4.7% | −3.0% to +0.8% | −6.3% to −4.1% |
| 9.52 mm | 9.97 mm | −3.1% to +4.2% | −2.7% to +0.6% | −5.2% to −3.2% |
| 12.7 mm | 13.335 mm | −4.2% to +3.2% | −3.3% to +0.3% | −5.4% to −3.7% |

The sizes after expansion are in Table 1 of the paper. It names the size before expansion for the 9.97 mm tubes only, so the other pairs are assumed.

| Test | Evidence | Check |
| --- | --- | --- |
| `published_coils_with_expanded_tubes_are_inside_the_range` (solver, airside) | Published | The 14 coils of Table 1 with their tubes, rows, fins and pitches are inside the range at Re 823, 2000 and 6900. Their Colburn factors and friction factors equal the published equations, written a second time as sums of logarithms, within 10⁻⁹. |
| `analytical_plain_fin_range_is_given_for_the_tube_size` (solver, airside) | Analytical | Tubes of 13.34 mm are inside, and tubes of 13.4 mm are not. The refusal, the list of an extended rating and the list of correlations give this limit. |
| `analytical_fan_flow_limits_match_each_dry_correlation` (solver, airside) | Analytical | The search for the airflow of a fan ends where the correlation does, also for tubes of 13.335 mm. |
| `illustrative_plain_fins_keep_their_correlation_from_slow_to_fast_air` (solver, selection) | Illustrative | Automatic selection takes the correlation for 13.335 mm tubes, and the estimate for 13.4 mm tubes. |

**Tests that notice a change.** Seven wrong changes were made, each alone: 12.7, 13.3 and 13.5 mm as the largest tube, no tolerance for rounding, slower air for these tubes, and another limit in the refusal and in the list of correlations. At least one test failed each time.

## Plain-fin correlation in slow and fast air

For dry plain fins, the correlation of Wang, Chi and Chang (2000) gives the air film and the air pressure loss. The paper states limits for the dimensions of a coil, but none for the airflow. Its figures show at which airflows its 74 coils were tested, and the app uses the correlation over that range of collar Reynolds numbers (Re). In slower or faster air it takes the [channel estimate](#plain-fin-channel-film-against-the-wang-correlation), which gives no pressure loss.

| Tube outside diameter | Range in the app | Tests, read from Figs. 1 to 3 of the paper |
| --- | --- | --- |
| Up to 10.1 mm | Re 300 to 7000 at a face velocity of 0.3 to 6 m/s | The slowest at Re 264 to 435, depending on the coil. The fastest at about Re 5,400 for 6.7 mm tubes and 7,000 to 7,800 for 9.97 mm tubes. On the authors' own coils that is a face velocity of about 0.3 to 6.5 m/s. |
| Above 10.1 mm | Re 800 to 7000 | Re 823 to about 19,000 |

Between Re 800 and 5000 small tubes may have any face velocity, because Re 5000 is above 6 m/s on the smallest ones. Tubes above 10.1 mm were tested in faster air too, but the app stops at Re 7000 for them as well. That is about 4 m/s on 12.7 mm tubes.

**How well it fits in slow air.** The paper has 88.6% of all films and 85.1% of all friction factors within 15%. In slow air the correlation is less certain. Fig. 4 of the paper compares calculated with measured values, and the largest values there can only come from tests below Re 800.

- **Films.** 33 of these points can be read clearly. 22 are within 15% and 24 within 20%. The calculated films are −39% to +67% off. With about 14 more points, which others partly hide, about three quarters are within 15%.
- **Friction factors.** Of 28 clear points, 21 are within 15% and 24 within 20%, from −24% to +74%.
- **Two coils over their whole airflow.** Fig. 1 gives the measured films of two four-row coils with 9.97 mm tubes. From Re 369 to 7127 the calculated film is 1 to 17% lower. The correlation was fitted to these two coils as well, so this is no independent check.
- **Tests that disagree.** The paper does not use the tests of McQuiston (1978) and Kayansayan (1993). In Fig. 1 the films of their similar coils are 35 to 45% lower.
- **Few tests.** Small tubes with three rows were tested at 0.5 to 2.5 m/s only. Fins more than 3.21 mm apart were tested on the large tubes only, although the paper and the app accept up to 8.7 mm for all.

**Same equations.** 71 of the 74 coils can be built in the app. 639 ratings of them at 0.3 to 6 m/s, with extrapolation allowed, agree with a separate calculation of the published equations within 2 × 10⁻¹⁵. On 19,116 illustrative coils neither the film nor the pressure loss falls when the air gets faster, from Re 250 to 8000.

**Against the channel estimate in slow and fast air.** 80 illustrative coils with staggered tubes were rated with both at 0.2 to 8 m/s: tubes of 7 to 12.7 mm, one to six rows, fins 1.3 to 2.6 mm apart. The heat is that of a rated coil with hot water at 1 m/s, and that of tubes at one temperature with an assumed condensing film of 5,000 W/(m²·K). From the estimate to the correlation, below Re 800 and above Re 5000, the least, the median and the greatest difference are:

| Air | Ratings | Air film | Heat with hot water | Heat with condensing film | Pressure loss |
| --- | ---: | --- | --- | --- | --- |
| Slow: 0.3 to 1.0 m/s, Re 310 to 791 | 630 | −84.5%, −35.2%, +3.2% | −17.6%, −1.5%, +1.1% | −19.0%, −5.1%, +1.7% | 0.5 to 31 Pa |
| Fast: 3.1 to 6.0 m/s, Re 5006 to 6989 | 1,445 | −39.6%, +25.9%, +121.6% | −7.6%, +2.0%, +16.8% | −9.2%, +9.6%, +51.7% | 21 to 600 Pa |

With the condensing film, 99% of the ratings in slow air give less heat than the estimate, and coils with one row 6 to 19% less. In fast air 80% give more. Wet coils outside the wet correlations use the dry film too. The [chilled-water coil with inner-grooved tubes](../examples/grooved-chilled-water.thermocoil.json) cools 1.4% less than with the estimate at 0.28 times its airflow, and 6.8% more at 2.9 times.

**The ends of the range.** Outside the range the app takes the estimate, so the film makes a step there. At the lower end the estimate is 1.3 to 6.4 times the correlation, and gives up to 23% more heat with the condensing film. At the upper end it is 0.45 to 1.34 times the correlation. In still slower air the heat is therefore more likely too high than too low.

**Ratings that stop.** A rating stops when the air would lose more than 1% of its pressure, about 1,000 Pa. Of 1,500 random illustrative coils with the dimensions of the paper, 31 reach that inside the range, at 3.5 m/s or more. 23 of them have five or six rows.

**12.7 mm tubes.** The paper states tube diameters up to 12.7 mm. The app also accepts these tubes [with their size after expansion](#tubes-of-127-mm-after-expansion). There the fit to the tests on such tubes is described too.

**Projects saved with the estimate** keep it. A dry coil names the estimate, and the status bar says that the project keeps its own models. A wet or fouled coil holds the film as a number, so it opens as a fixed value. In both cases **Simulation setup** can have the film calculated again, with the correlation.

| Test | Evidence | Check |
| --- | --- | --- |
| `measured_plain_fin_coils_show_the_tested_airflows` (solver, airside) | Measured | The 18 films of the two coils in Fig. 1. The calculated ones are up to 17% lower and never higher. Up to Re 7000 the coils are inside the range. |
| `analytical_plain_fin_range_is_given_for_the_tube_size` (solver, airside) | Analytical | Tubes of 10.1, 10.2 and 12.7 mm inside and outside their ranges. A tube size or face velocity that rounding puts just beyond a limit stays inside. The refusal, the list of an extended rating and the list of correlations give the range of the tube size. |
| `analytical_fan_flow_limits_match_each_dry_correlation` (solver, airside) | Analytical | The search for the airflow of a fan ends where the correlation does, for tubes of 7.0, 8.4, 10.1 and 12.7 mm and for the other fins. |
| `illustrative_plain_fins_keep_their_correlation_from_slow_to_fast_air` (solver, selection) | Illustrative | Automatic selection at 0.25 to 6.2 m/s: the correlation with its pressure loss inside the range, the estimate without one outside. With published ranges it refuses instead and names the range. |
| `illustrative_weak_fan_finds_its_operating_point_in_slow_air` (solver, fan_system) | Illustrative | A weak fan that moves the air at about 0.4 m/s. |
| `illustrative_cabinet_prescribed_film_wang_bounds` (solver, cabinet) | Illustrative | A cabinet with 0.46 to 0.54 m/s is inside the range. One with 0.24 m/s is refused, or listed as extrapolated. |
| `illustrative_projects_saved_with_the_estimate_keep_it_until_it_is_replaced` (desktop) | Illustrative | A dry and a fouled coil saved with the estimate, opened again and rated, and then with the film calculated by the correlation. |

**Tests that notice a change.** 26 wrong changes were made, each alone: other ends of the range, other tube sizes and face velocities, other ends for the search of a fan's airflow, a film changed by a tenth, and refusals, notes and the list of correlations without these numbers. At least one test failed each time.

## Plain-fin channel film against the Wang correlation

The app uses the [plain-fin channel film](physics-models.md#calculated-plain-fin-channel-air-film) for plain fins where it does not use the correlation of Wang, Chi and Chang (2000): in slower or faster air than its coils were [tested in](#plain-fin-correlation-in-slow-and-fast-air), for dimensions outside its data and on inline tubes. This comparison shows that the film is not conservative: it can be too high or too low. The notes in the app give the largest differences found here, also those with [wide fins](#wide-fins). All coils here are illustrative, and none is measured.

**Comparison.** It covers 80 dry coils with staggered tubes: four tube sizes from 7 to 12.7 mm, one to six rows, and fins 1.3 to 2.6 mm apart. The face velocity goes from 0.3 to 7.0 m/s in steps of 0.1 m/s. Both films were calculated wherever each is inside its own range. That gives 4,220 pairs, from 0.3 to 6.3 m/s. The heat is compared for a rated coil with hot water at 1 m/s, and for tubes at one temperature with an assumed condensing film of 5,000 W/(m²·K). Three values in a cell are the least, the median and the greatest.

| Face velocity (m/s) | Pairs | Channel film over Wang film | Heat with hot water | Heat with condensing film | Share with more heat |
| --- | ---: | --- | --- | --- | ---: |
| 0.3 to 0.9 | 465 | 1.00, 1.58, 6.44 | −1.1%, +1.7%, +20.1% | +0.2%, +5.5%, +22.1% | 98% |
| 1.0 to 1.9 | 800 | 0.74, 1.16, 3.60 | −7.3%, +0.8%, +12.1% | −14.2%, +4.0%, +15.6% | 77% |
| 2.0 to 2.5 | 480 | 0.66, 1.01, 2.22 | −9.4%, 0.0%, +10.4% | −19.4%, +0.2%, +12.5% | 50% |
| 2.6 to 3.5 | 800 | 0.58, 0.91, 1.86 | −11.8%, −0.7%, +9.1% | −26.6%, −3.6%, +11.2% | 32% |
| 3.6 to 6.3 | 1,675 | 0.45, 0.78, 1.50 | −14.3%, −1.9%, +9.5% | −35.5%, −10.3%, +12.5% | 19% |

- **Largest differences.** The film inside the tubes was varied from 200 W/(m²·K) to no resistance at all. The heat with the channel film was then up to 23% higher and up to 38% lower. The notes in the app give these two numbers.
- **Rows.** The excess of 23% belongs to coils with one row. With two to six rows it was at most 11%.
- **Limits of the comparison.** It ends where the app stops using the Wang correlation, so it does not cover the airflows at which the app takes the channel film for staggered tubes. At the low end of the comparison this film was always the higher one. Inline tubes were not compared. On tubes of 13.2 and 13.3 mm with the same fins, the differences stay within these two numbers.

### Wide fins

With fins farther apart, the channel film falls short in slower air already. The paper tested fins more than 3.21 mm apart only on four rows of 13.335 mm tubes, at pitches of 31.75 × 27.5 mm. This comparison therefore takes illustrative coils with these dimensions and three of the tested fin pitches. Each cell gives the channel film over the Wang film, and the difference in heat with the condensing film.

| Face velocity (m/s) | Fins 3.81 mm apart | Fins 5.75 mm apart | Fins 8.7 mm apart |
| ---: | --- | --- | --- |
| 0.6 | 1.13 times, +4.1% | 0.89 times, −5.8% | 0.77 times, −16.2% |
| 1.0 | 0.87 times, −6.1% | 0.69 times, −20.2% | 0.60 times, −30.9% |
| 1.5 | 0.71 times, −15.9% | 0.57 times, −30.2% | 0.50 times, −39.9% |
| 2.0 | 0.63 times, −22.7% | 0.51 times, −36.2% | 0.45 times, −45.1% (e) |
| 3.0 | 0.53 times, −31.1% | 0.44 times, −42.9% (e) | 0.39 times, −50.9% (e) |
| 4.0 | 0.48 times, −36.0% (e) | 0.40 times, −46.7% (e) | 0.35 times, −54.1% (e) |

(e) The air between the fins is no longer laminar, because the channel Reynolds number is above 2300. The app then lists the channel film as extrapolated. This begins at about 3.9, 2.6 and 1.7 m/s.

- **Numbers in the notes.** From 0.8 m/s on, all three coils give less heat with the channel film. This holds for films inside the tubes from 1,000 W/(m²·K) to no resistance at all. The largest shortfall is 57%, at 4.4 m/s with fins 8.7 mm apart. Where the air between the fins is laminar, it is 42%.
- **Other rows and tubes.** With the condensing film, coils with two, three and six rows and with tubes of 7 to 9.52 mm give less heat from 0.9 m/s on as well. But the paper has no tests of such coils with fins this wide.
- **One row.** Here the channel film mostly gives more heat with wide fins. That says little, because one-row coils were tested only with fins up to 2.43 mm apart.

### Reports, tests and checks

**Reports** give the film of the rating, its Reynolds number and its source. With automatic selection, for example, the [R134a condenser](../examples/dry-r134a-condenser.thermocoil.json) is rated with 47.7 W/(m²·K), while its file holds 42 W/(m²·K).

| Test | Evidence | Check |
| --- | --- | --- |
| `illustrative_plain_fin_channel_differs_from_wang_as_its_notes_say` (solver, airside) | Illustrative | Calculates the 4,220 pairs again, for three films inside the tubes. The largest differences have to be those in the notes of a rating. Below 1 m/s the channel film always gives more heat, below 2 m/s in 80 to 90% of the cases, and above 2.5 m/s in 20 to 30%. The list of correlations has to say when the film can be too high, and when it can be too low. |
| `illustrative_plain_fin_channel_falls_short_between_wide_fins_as_its_notes_say` (solver, airside) | Illustrative | Calculates the three coils with wide fins at 0.5 to 4.4 m/s, for three films inside the tubes. The notes have to give the face velocity from which all of them give less heat, and the largest shortfall. Where the air between the fins is laminar, the shortfall has to be 42%. |
| `illustrative_inline_plain_fins_get_a_calculated_channel_film` (solver, air_film_and_flow) | Illustrative | The setup page and the rating of an inline condenser say that the film can be too high or too low. The setup page has to name faster air and wide fins. |
| `illustrative_native_evaporators_rate_skewed_faces_with_calculated_films` (solver, face_map) | Illustrative | So does the rating of an evaporator with uneven air. |
| `illustrative_reports_give_the_plain_fin_channel_film_and_its_source` (reports) | Illustrative | Inline tubes with even air: the report gives the film of the rating and its source, and says that the film can be too high. It has to name faster air and wide fins as well. |
| `illustrative_reports_name_a_film_without_a_pressure_loss` (reports) | Illustrative | Among others, inline tubes with uneven air: the workbook names the source and gives the film once. |

**Tests that notice a change.** Another claim or other numbers were put into the notes, the setup page and the list of correlations. The two notes were exchanged, the film was changed by a tenth, and the reports left out the film or its source, or gave the film twice. Each of these 12 changes was made alone, and at least one test failed each time. Eight more concern wide fins. They were left out of the note for even air, the note for uneven air, the setup page and the list of correlations. A note got another shortfall, another face velocity, or no fin spacing of the 80 coils, and the film was raised by a tenth. Again at least one test failed each time.

## Air films for each design of a study

Automatic selection stores the calculated air film of a wet or fouled coil as a number. A design study calculates this number for each design, from the correlation that gave it for the open coil, so the film follows the fins, the rows and the airflow. Nothing here is measured. [How it works](design-studies.md#air-film-of-each-design)

**Two sweeps.** Each combines four fin pitches, two, three, four and six rows, and three airflows. The first varies the [chilled-water coil with inner-grooved tubes](../examples/grooved-chilled-water.thermocoil.json), which condenses water from the air. The second varies the [hot-water coil](../examples/dry-hot-water.thermocoil.json), here with staggered rows 22 mm apart and fins fouled by 10⁻⁴ m²·K/W. All films come from the dry plain-fin correlation of Wang, Chi and Chang (2000), inside its data.

| Sweep | Rated designs | Film of the open coil (W/(m²·K)) | Films of the designs (W/(m²·K)) | Heat with the film of the open coil instead |
| --- | ---: | ---: | ---: | ---: |
| Chilled water, wet | 48 of 48 | 55.0 | 32.6 to 80.8 | −7.1% to +5.4% |
| Hot water, fouled | 36 of 48 | 53.2 | 37.3 to 73.3 | −10.4% to +10.2% |

The 12 designs without a rating have six rows. They lose more water pressure than the water table covers.

All 84 rated designs have exactly the film and the heat that a single rating on automatic selection gives them. With `keep_air_film`, every design has the film of the open coil. For this comparison each single rating ran on the same kind of thread as in the study. The math library rounds some powers differently on the main thread of a program, so the heat of one coil can differ there in the last of 16 digits.

**One correlation for the whole study.** Automatic selection changes from one correlation to another where the source data end, and the film makes a step there. The step was calculated for 80 illustrative hot-water coils with staggered tubes of 7 to 12.7 mm, one to six rows and fins 1.3 to 2.6 mm apart. All of them change from the plain-fin channel to Wang, Chi and Chang (2000) at a face velocity of 0.3 to 0.5 m/s, and the film falls by 22 to 84%. The largest step, from 85.5 to 13.3 W/(m²·K), is that of the 9.52 mm tubes with six rows and the closest fins. At 4.3 to 6.5 m/s they change back to the channel, with steps of −55% to +34%. A search for the best design would take such a step for an advantage, so a study stays with the correlation of its open coil.

**Two segments.** For a coil with two segments, automatic selection calculates the film at the airflow of the whole coil. The study does the same, so its designs agree with single ratings, but both have too high a film. In three fouled versions of the [R134a condenser with two segments in a V](../examples/dry-r134a-condenser-v-pair.thermocoil.json), a film for each segment gives 0.6%, 2.1% and 12.9% less heat.

| Test | Evidence | Check |
| --- | --- | --- |
| `illustrative_each_design_is_rated_with_the_air_film_of_its_own_coil` (solver, study_air_film) | Illustrative | Eight designs each of the wet water coil, a fouled water coil and a fouled R410A condenser with two segments, with other fin pitches, rows and airflows. Every design has the film and the rating that automatic selection gives it alone, and a note names the correlation. |
| `illustrative_a_measured_or_kept_air_film_stays_in_every_design` | Illustrative | A measured film, and a calculated one with `keep_air_film`, are the same in all designs. |
| `illustrative_a_design_outside_the_manufacturing_limits_has_its_air_film_too` | Illustrative | Designs that are too long to be built are not rated, but they have the films of the same designs without that limit. |
| `illustrative_the_air_film_follows_a_varied_volume_flow` | Illustrative | The wet water coil at two entered volume flows. |
| `illustrative_a_design_outside_the_film_data_is_extrapolated_only_when_allowed` | Illustrative | Fins 1.0 mm apart, where the data start at 1.19 mm. With extrapolation the design has the film and the list of the clean coil, whose rating evaluates the correlation by itself, and it opens with a fixed film. The wet water coil lists its cold water as well, under one warning for both. With published ranges the design is refused with the reason. An inline design is refused too. |
| `illustrative_a_study_with_calculated_films_stops_and_continues` | Illustrative | A genetic search that was stopped, saved and continued ends like one that was not. Its confirmed design opens with its film and gives the same heat. |
| `illustrative_the_air_film_uses_the_air_of_automatic_selection` | Illustrative | A project that is rated with another air provider. The study recognizes its film and calculates the others with the humid air of automatic selection. |
| `illustrative_the_film_of_a_design_is_the_one_of_automatic_selection` (solver, selection) | Illustrative | Eleven coils from eight correlations, each with another airflow, another fin pitch and an entered volume flow. A film that differs from the calculated one by 0.1% counts as measured. A project that names its correlation has no calculated number. |
| `illustrative_the_page_shows_the_air_film_that_a_study_calculated` (desktop, results) | Illustrative | The results list the film of the selected design and of the current one, and none in a study that kept the film. |
| `illustrative_study_calculates_the_film_of_each_design_unless_it_is_kept_or_measured` (desktop) | Illustrative | The wet water coil in the app without a window: with **Correlation**, with **Keep the air film of the open coil**, and with the calculated and another number as **Measured value**. The text below **Run study**, the study setup in the files, the films of the designs, and what an opened design shows. |
| `illustrative_the_study_table_lists_the_air_film_of_each_design` (reports) | Illustrative | The column of the CSV, and its absence in a study that kept the film. |
| `illustrative_the_command_says_where_the_air_film_of_the_designs_comes_from` (command line) | Illustrative | The first line of the command for a measured and for a calculated film. |

Each part of this calculation was also switched off once in a copy of the source, 35 in all, and at least one test failed each time.

## Saved projects that follow your changes

The app opens a saved project on automatic selection wherever that leaves the project just as it was saved. The models and a calculated air film then follow later changes. Nothing here is measured. [User manual](user-manual.md)

**Opening changes nothing.** All 43 entries of the **Examples** menu were opened, saved and opened again by this rule. The project, the choice of the air film and the rating with every segment stay the same. 34 stay on automatic selection, 20 with **Correlation** and 14 with **Measured value**. The other nine keep their own models:

- the saturated condensation and the saturated boiling section in a microchannel, for R32 and R410A;
- the full-path evaporator for R32 and R410A, whose files leave out condensation from the air;
- the boiling section with a partly wet plain fin for R32 and R410A;
- the stratified condensing section for R134a.

Of the 57 project files in the `examples` folder, 44 open with automatic selection and 13 with their own models, all with the rating of their stored models.

**Coils from automatic selection.** 258 coils were made from the 43 examples, with 5% more air and both choices of the air film: clean, fouled at an entered volume flow, and with three times the tube-side flow and extrapolation off. Saved and opened again, each one is on automatic selection with the same project, air film and messages. 54 of them cannot be rated. In 36 the only reason is a flow beyond the published ranges. The other 18 have inputs that their models never take, such as fouling on wet plate fins or a measured film with a fan curve.

**Coils that selection refuses.** Such a coil opens on automatic selection, which refuses it with the same message as before it was saved. In a survey of 3,612 coils made from the examples, with other refrigerants, duties, pressures and air, selection refused 1,052 whose inputs are complete. All of them were rated with their stored models, at four segments per tube. These refuse 1,038 as well. The other 14 give a result and are of three kinds:

- the [R134a condenser with two segments in a V](../examples/dry-r134a-condenser-v-pair.thermocoil.json) with extrapolation off. Selection takes the refrigerant flow of both segments for that of one. It finds 796 kg/(m²·s), beyond the published 750, where each segment has 398;
- R134a condensing at low flow and 712 kPa absolute. Selection asks for native CoolProp outside 900–1150 kPa, although the embedded table covers 600–1400 kPa;
- a water coil with a refrigerant as its single-phase fluid, which selection does not accept.

If such a coil was rated already, it keeps the models of that rating: as a design of a study, in a file saved with its rating, and in a workbook. In a file without a rating it is refused after opening.

**Changes after opening.** Each of the 34 reopened examples was given nine changes: 1.5 and 0.7 times the airflow, 0.7 and 1.3 times the tube-side flow, air 3 K warmer, air at 8% relative humidity, fins 20% closer, tubes 20% longer, and fouled fins. The ratings with the stored models and on automatic selection compare like this:

| Rating after the change | Cases |
| --- | ---: |
| The same | 250 |
| Another heat, because the film or the model follows the change | 16 |
| Rated on automatic selection, refused by the stored models | 10 |
| Refused by both | 30 |
| Refused on automatic selection, rated by the stored models | 0 |

The largest difference is that of the chilled-water coil with inner-grooved tubes at 1.5 times its airflow, which cools by 3.481 kW instead of 3.396 kW.

**What the file cannot tell.** It does not record whether the models were chosen automatically. Models that a user wrote into the file, or a measured film, therefore count as chosen by the app if they equal its choice, and can change after an edit. A film that was calculated in another way counts as measured and stays. A file that names the film correlation of a wet coil or of fouled fins keeps its own models. Automatic selection would write that film as a number, and a rating saved with the project would then no longer belong to it.

| Test | Evidence | Check |
| --- | --- | --- |
| `illustrative_stored_project_tells_how_automatic_selection_can_go_on` (solver, selection) | Illustrative | The choice of the air film for a condenser with a predicted film, with an entered volume flow, with fouled fins before and after selection and at another airflow, with an entered film, and for a project without entries. Two projects whose models selection would change. |
| `illustrative_written_air_film_leaves_the_rounding_of_a_stored_one` | Illustrative | Five coils whose film selection writes as a number: wet, wet with uneven air, fouled, flat tubes, and wet flat tubes. A stored number that is off by 10⁻¹² of its value stays, and one that is off by 10⁻⁶ is replaced. |
| `illustrative_every_example_opens_as_its_file_describes_it` (desktop) | Illustrative | All 43 menu entries in the app without a window: each has one file, opens like it, and opens in the same way again after it was saved. The nine that keep their own models are listed by name, and so are the 16 whose pages say that the air film is a fixed value. |
| `illustrative_saved_coils_open_again_on_automatic_selection` | Illustrative | The 258 coils, saved to a file and opened from it. |
| `illustrative_refused_project_keeps_its_models_only_if_they_have_rated_it` | Illustrative | The R134a condenser with two segments in a V and extrapolation off is refused in a file without a rating. As a design of a study, in a file with its rating and in a workbook it keeps its models. With a bore of zero it gets automatic selection. |
| `illustrative_project_that_cannot_run_opens_with_other_models` | Illustrative | A condenser that names an entered film but holds none opens with a film from a correlation and is rated. |
| `illustrative_reopened_wet_coil_follows_the_airflow_unless_its_film_was_measured` | Illustrative | The wet water coil with inner-grooved tubes opens with its rating. At 1.5 times the airflow its film is that of a project that was never closed. A measured film stays, and the pages say so. |
| `illustrative_unfinished_project_keeps_the_film_that_was_entered` | Illustrative | A coil without its tube pitch, saved with a measured film and without one, and completed after it was opened. |
| `illustrative_status_says_when_an_opened_project_keeps_its_own_models` | Illustrative | The status bar for a file with its rating, for a workbook and for two designs of a study. |
| `illustrative_example_keeps_its_models_until_automatic_selection_is_asked_for` | Illustrative | The stratified R134a section is rated as stored. With another refrigerant and with a tenth of its flow it is refused with a pointer to **Simulation setup**, with a bore of zero without it. After a press on the button there, it is rated with a tenth of its flow. |
| `illustrative_another_fin_profile_replaces_a_measured_film` | Illustrative | Another fin profile on round and on flat tubes clears a measured film, and the film of the new louvers is calculated. |
| `analytical_a_study_belongs_to_the_project_with_its_volume_flow` (desktop, studies) | Analytical | A study of a project with a volume flow belongs to it at another stored mass flow, but not at another volume flow. |

Each part of this rule was also switched off once in a copy of the source, 36 in all, and at least one test failed each time.

## Examples that open as their files describe them

Every example of the **Examples** menu opens as its file describes it. Nothing here is measured. [User manual](user-manual.md)

**All 43 examples.** Each menu entry is equal to one file in the `examples` folder. Each was rated twice, as its file describes it and as the app opens it. The heat, the pressure losses and all 11,518 segments are identical. [Which of them stay on automatic selection](#saved-projects-that-follow-your-changes)

**Examples that are changed.** Some examples keep their own models until the reader selects others, so the app says where that matters. For example, the stratified R134a section is refused at a tenth of its flow. The status bar gives the reason and points to **Simulation setup**, where automatic selection takes a model that rates the coil. A change of refrigerant leads to the same pointer. An entry that automatic selection would stop at as well, such as a bore of zero, does not. The same applies to projects that are opened from a file.

**Air films that stay.** An air film that a project holds as a number does not follow the dimensions or the airflow. For 16 of the 43 examples a correlation could calculate it, and **Geometry**, **Airside** and **Simulation setup** say so. The effect was calculated for the two wet coils with inner-grooved tubes, at 0.6 and 1.5 times their airflow and at 0.75 and 1.4 times their fin pitch. The heat with the number in the file differs there by at most 2.5% from that with the correlation.

| Test | Evidence | Check |
| --- | --- | --- |
| `illustrative_agreement_compares_the_models_and_the_source_of_the_film` (solver, selection) | Illustrative | Projects that automatic selection rates as they are stored, and projects with another rating model, an entered film, an air pressure loss that selection would not predict, a dry surface that it would rate wet, or missing inputs. |
| `illustrative_wet_water_coil_rates_the_same_after_selection` | Illustrative | The wet water coil with inner-grooved tubes, rated with the correlation of its film and with the film written from it. |
| `illustrative_wet_evaporator_rates_the_same_after_selection` | Illustrative, native CoolProp | The same for the wet R410A evaporator. |
| `illustrative_setup_page_shows_where_the_air_film_of_an_example_comes_from` (desktop) | Illustrative | **Measured value** is marked for an entered film, and a press on **Correlation** has the film calculated. A flat-tube example that gets louvers names their correlation, which is then marked and kept. Its entered film stays when another duty is chosen. |
| `illustrative_cancelled_rating_says_nothing_about_the_models` | Illustrative | A cancelled rating does not count as refused. |

The desktop tests of the menu entries and of their models are [listed above](#saved-projects-that-follow-your-changes). Each part of the rule was also switched off once in the source, and the tests for it failed.

## Design studies that keep every rated design

A design study goes on when its progress file cannot be saved, for example while a virus scanner holds it. Every rated design is kept, whatever ends the study. All coils here are illustrative. A full disk was only simulated, by a write that fails halfway, and no network drive was tried. [How studies are saved](design-studies.md#run-and-resume)

**Files that cannot be written.** The finished command-line program ran a study of 160 designs of an R410A condenser, four at once, while a test disturbed its files.

| What happened | Result |
| --- | --- |
| Another program held the progress file for 0.1 s | Finished, with every design in the progress file |
| It held the file to the end | Finished, with a warning that the file lacks the last designs |
| The folder of the file was away for 0.4 s | Finished, with every design in the progress file |
| Another program held the results file, and no progress file | Every design in a new file |
| Too little memory to confirm the best of 8 other designs, and no progress file | All 8 in a new file |
| The program was killed | 67 designs saved |

The results are equal to those of the undisturbed study in every character. So are those of the studies that were continued after the last two rows.

**An error in the middle.** A study of 60 designs was ended with an error. The other designs being rated at that moment still finish, and all are kept.

| Rated at once | Error at design | Rated and kept |
| ---: | ---: | ---: |
| 4 | 5 | 8 |
| 4 | 20 | 23 |
| 11 | 5 | 15 |
| 11 | 20 | 33 |

**Random stops.** Studies were stopped at random moments with 2, 4 or 11 designs at once, written to JSON, read back and continued until they ended. Each row is 150 studies.

| Study | Stops | Designs rated again |
| --- | ---: | ---: |
| 60 designs in a grid | 551 | 0 |
| The same, with 24 designs confirmed on a finer mesh | 743 | 0 |
| Genetic search of 100 designs, with 24 confirmed | 1,059 | 0 |

All 450 studies ended with exactly the results of the same study without a stop.

**Time to save.** The whole study is written each time, about every second and once more at the end. One save of the larger file takes 0.06 s. These are studies of a small R410A condenser with 11 designs at once.

| Designs | Size of the file | Time without a progress file | Time with one |
| ---: | ---: | ---: | ---: |
| 1,024 | 2.6 MB | 0.7 s | 0.8 s |
| 4,096 | 9.6 MB | 2.7 s | 3.1 s |

| Test | Evidence | Check |
| --- | --- | --- |
| `illustrative_a_study_that_its_caller_ends_keeps_every_rated_design` (solver, studies) | Illustrative | Five designs, with one, two and five at once. The caller ends the study at the start, among the designs or among the confirmations. As many designs are kept as were rated, and the continued study equals the undisturbed one. |
| `illustrative_a_stopped_study_keeps_the_designs_behind_a_slower_one` | Illustrative | The first design is held up while the other four are rated, and later the first confirmation in the same way. After the stop, saving and opening, only the design that was held up is rated again. Files whose waiting results do not fit the study are refused. |
| `illustrative_a_slow_design_does_not_keep_the_caller_waiting` | Illustrative | The fourth design is held up until the caller has seen the third one twice. |
| `illustrative_a_design_beyond_the_memory_limit_costs_no_rated_design` | Illustrative | The fourth design needs too much memory while the first three are being rated. |
| `analytical_a_study_goes_on_while_its_progress_file_cannot_be_written` (files) | Analytical | The folder is missing at the first save, and later goes away and comes back. The last good file is untouched, no temporary file is left, and one later save holds every design. |
| `analytical_a_progress_file_that_another_program_holds_is_saved_later` | Analytical | A real lock on the file, for a moment and for longer. |
| `analytical_a_write_that_fails_halfway_leaves_the_last_file` | Analytical | The simulated full disk. |
| `analytical_a_study_without_a_results_file_is_rescued_beside_it` | Analytical | New names beside the results file, and the folder for temporary files when its folder is gone. |
| `illustrative_a_study_finishes_while_another_program_holds_its_progress_file` (command line) | Illustrative | The built program with 120 designs and a real lock from another process: the same results, a warning, and a progress file that goes on to the same results. |
| `illustrative_a_study_that_ends_early_keeps_its_designs_in_a_new_file` | Illustrative | Too little memory, with and without a progress file. Both continue to the same results. |
| `illustrative_a_finished_study_is_kept_when_its_results_cannot_be_written` | Illustrative | A folder has the name of the results file. |
| `illustrative_a_study_goes_on_when_its_progress_cannot_be_saved` (desktop) | Illustrative | The texts of the run panel while the study goes on and when it is finished. |
| `illustrative_a_study_without_designs_leaves_the_results_in_the_window` | Illustrative | A progress file that cannot be written, and a stop before the first design. A study that was stopped with a design waiting shows it and can be continued. |
| `analytical_the_end_of_a_study_says_what_to_do_about_its_progress_file` | Analytical | The messages of finished, stopped and failed studies. |

## Joints between circuits in different rows

Two circuits in different rows can join at the outlet unless they cross the rows in opposite directions. Each path is judged by its own tubes. All checks here are analytical or illustrative. No coil with such a joint was measured. [Rules](physics-models.md#hairpin-circuits-and-y-joints)

**Which circuits can join.** 78 pairs of circuits on coils of 2–4 rows were joined at the outlet, 30 of them in the same rows and 48 in different rows. All of them join in either order.

**Random layouts.** A second set of rules was written from the documentation, without the program's code. It was compared with the program for every ordered pair of circuits and every place for a joint, in 40,000 random layouts of 1–5 rows and 2–16 tubes per row. The two agree in all 3.5 million cases: whether the joint is allowed, the reason if it is not, that path 1 is the circuit selected first, and that separating a joint at the outlet gives the two circuits back. Wherever the message says that the two can join at the outlet, they can.

**Generated coils.** **Generate hairpin circuits** can put subcooling circuits beside circuits joined in pairs. On two rows, a circuit that gives its hairpins of one row to the subcooling circuits stays in the other row, beside a circuit that crosses both. All 30,322 settings with pairs were tried for 1–5 rows, 4–28 tubes per row and up to four subcooling circuits, and each gives a valid layout. Settings with two rows, the refrigerant entering against the air, subcooling circuits and the pairs joined at the outlet are the hardest. 590 of them were checked further:

- In the STEP drawings of the 590 coils every solid is closed, and no part runs through another.
- 380 random illustrative R134a, R32 and R410A condensers of this kind were rated with a Y-joint K of zero, and again with their joints taken apart. Ten leave the pressure range of the condenser model either way. For the other 370 the heat agrees within 7.8 × 10⁻⁸ and the pressure loss within 1.8 × 10⁻⁷.

**Direction of generated coils.** A design study that changes the circuits gives every design the direction of the open coil. The circuits that cross rows decide it, because a circuit that stays in one row has none.

- A design with the circuit count of the open coil must have exactly its circuits. This holds for all 7,616 generated coils tried, of 1–4 rows and 4–16 tubes per row with up to three subcooling circuits.
- In 510 random illustrative R134a, R32 and R410A condensers with two rows and subcooling circuits, turning the flow around changed the heat by −6.42% to +0.44%, with a median of −0.58%. In 130 of them it changed by more than 1%.
- A study of 4–12 circuits was run on an illustrative two-row R410A condenser with two subcooling circuits, once with ten circuits in the open coil and once with four circuits joined in pairs. From either coil, all nine designs are rated against the air, and the design equal to the open coil has the same heat.

**Ratings.** A joint at the outlet without a loss of its own should change nothing. In 530 random illustrative coils of 2–4 rows, circuits were cut by rows, with and against the air. Two circuits in different rows were joined in both orders, with a Y-joint K of zero, and compared with the same circuits left separate. The coils are R134a, R32 and R410A condensers, R134a evaporators, and hot-water and wet chilled-water coils.

All 1,052 joints that are rated agree with the separate circuits within 3.2 × 10⁻⁷ in heat, 6.2 × 10⁻⁷ in pressure loss and 5.0 × 10⁻⁶ in the flow of a path.

The other 8 joints belong to four R134a evaporators that stop with an error, joined or not. In 980 further joints a Y-joint K of 2 added `K G²/(2ρ)` of the joined flow within 1 × 10⁻⁵ Pa.

**Other coils.** The same comparison was made on condensers with subcooling circuits, on coils of two segments, and with uneven air over the face. In all 372 joints that are rated, the heat agrees within 2.1 × 10⁻⁷ and the pressure loss within 2.0 × 10⁻⁷. With sized headers a joint does change the rating, because the joined flow enters the outlet header at the height of path 1's last tube. In 179 joints the heat changed by up to 0.44% and the pressure loss by up to 7.4%. One R134a evaporator with sized headers stopped because its circuits did not balance. At a flow 0.2% higher it rates, and there the coil with separate circuits stops instead. [Limitation](known-limitations.md)

**STEP drawings.** All 1,125 randomly edited coils with joints at the outlet are exported, and every solid is closed. Parts can run through each other as in other circuits joined by hand, and the export lists every pair that a separate check finds. [What is drawn](project-format.md#step-geometry)

| Joints at the outlet | Coils | Parts in each other | After **Tidy hairpin order** on every circuit |
| --- | ---: | ---: | ---: |
| Some between circuits that end in different rows | 724 | 210 | 92 |
| All between circuits that end in one row | 401 | 145 | 84 |

| Test | Evidence | Check |
| --- | --- | --- |
| `analytical_circuits_in_different_rows_join_at_the_outlet_in_either_order` | Analytical | Coils of 2–4 rows and 8 tubes per row, with two bands of tubes cut into two circuits each, after every row, with and against the air. All 144 ordered pairs join, the circuit selected first is path 1, and only a path that crosses rows gives the circuit a direction. |
| `analytical_generated_pairs_join_beside_subcooling_circuits` | Analytical | Coils of 2–4 rows with one to three subcooling circuits in either outer row and at either end, with and against the air. Every pair joins, after each middle row or at the outlet. |
| `analytical_a_layout_flows_against_the_air_when_every_crossing_circuit_does` | Analytical | Two circuits in row 1 and two across rows 2 and 3. The coil flows against the air when the two that cross rows do, and no longer once one of them is turned around. A coil of one row has no direction. |
| `analytical_generated_circuits_keep_the_direction_beside_subcooling_circuits` (study) | Analytical | The open coil has two rows, four circuits and two subcooling circuits that leave circuits 1 and 2 in row 2 only. With and against the air, with and without Y-joints, the designs with 2, 3 and 4 circuits keep its direction, and the one with 4 has exactly its circuits. |
| `analytical_generating_again_keeps_the_direction_and_joins_the_pairs` (desktop) | Analytical | The circuit page shows that the refrigerant enters such a coil in row 2. Generating again changes nothing, and generating with pairs joins circuits 1 and 2, and 3 and 4. |
| `analytical_refused_joints_name_the_rule_that_forbids_them` | Analytical | On 3 rows, a joint after row 2 is refused with the advice to join at the outlet, which then works. Circuits in opposite directions are refused at both places, in the editor and in a project file, and a path that turns back into a row it has left is named. |
| `analytical_edits_of_a_joint_follow_the_path_that_crosses_rows` | Analytical | Path 1 stays in row 2 and path 2 crosses both rows. Path 2 can be turned around. After a hairpin of row 1 moves into path 1, neither path can turn around alone. |
| `analytical_circuits_in_different_rows_rate_the_same_joined_or_separate` | Analytical | The hot-water coil with circuits cut after row 1 or 2, with and against the air, joined within a band and across the two, in both orders. Path flows, heat and pressure loss are those of the separate circuits within 10⁻⁶, and only circuits against the air need repeated sweeps. |
| `illustrative_condenser_circuits_in_different_rows_rate_the_same_joined_or_separate` | Illustrative | The same with the R134a condenser at four times its flows, within 10⁻⁵. |
| `illustrative_generated_pairs_beside_subcooling_circuits_rate_as_separate_circuits` | Illustrative | The R134a condenser on two rows, with four generated circuits against the air, joined in pairs, and one subcooling circuit in either row. Heat and pressure loss are those with the joints taken apart, within 10⁻⁵. |

**Random presses.** In a longer run of the random-press test of the circuit editor, 40,000 presses were made on 200 coils whose circuits were cut by rows. They joined 237 pairs of circuits, and the layout was valid after every press.

## Condensers with slow vapor

In smooth horizontal tubes, Shah's (2009) correlation has condensation start with fast vapor, in its Regime I. Real coils also condense slower vapor, for example at part load. The complete R134a, R32 and R410A condensers rate it with the regimes that Shah gave in 2022, down to the mass flux where his Regime III begins. That is 34–48% of the flux that Regime I needs at the dew point. [Model](physics-models.md#condensation-with-slow-vapor)

Only the first two checks below are against measurements. The others are analytical or illustrative. No measured coil is among them.

**Measured films.** Meyer and Ewim measured R134a films in a smooth horizontal 8.38 mm tube at 40 °C, with the wall 3–10 K colder. They state an uncertainty of 10–12%. In that tube Regime I at the dew point takes 151 kg/(m²·s), and the lowest flux that is rated is 56 kg/(m²·s). The 100 points were read from Figures 9–13 of the authors' manuscript. An error is positive where the calculated film is too high. [Meyer and Ewim (2018)](https://doi.org/10.1016/j.ijmultiphaseflow.2017.11.015) · [Authors' manuscript](https://repository.up.ac.za/handle/2263/64144)

| Refrigerant and mass flux in kg/(m²·s) | Points | Mean size of the error | Mean error | Range | Points within 20% |
| --- | ---: | ---: | ---: | ---: | ---: |
| R134a, 200, fast vapor | 24 | 15.5% | +7.3% | −14 to +22% | 21 |
| R134a, 150, just below Regime I at the dew point | 24 | 5.8% | −0.7% | −22 to +11% | 23 |
| R134a, 100 | 34 | 9.4% | +4.1% | −28 to +21% | 31 |
| R134a, 75 | 11 | 8.3% | −0.3% | −18 to +12% | 11 |
| R134a, 50, below the lowest rated flux | 7 | 8.2% | −5.4% | −19 to +6% | 7 |
| R410A, 100 | 7 | 10.2% | −10.2% | −15 to −2% | 7 |

The complete condensers do not rate 50 kg/(m²·s) in this tube. That row evaluates their Regime II film.

The 45 R134a points at 75 and 100 kg/(m²·s) together are 9.2% off on average and 28% at most, with a mean error of +3.0%. The error grows with vapor quality: −20% below 0.2 (three points), −3% at 0.2–0.4 (16), +8% at 0.4–0.6 (19) and +15% above 0.6 (seven). It also grows with the temperature difference to the wall, from −2% at 3 K to +11% at 10 K. No film was measured above a quality of 0.82.

The R410A films are those of Jung, Cho and Park at 40 °C in a smooth horizontal 8.8 mm tube, where Regime I at the dew point takes 198 kg/(m²·s). They were read from Figure 8 of Shah (2009), at vapor qualities of 0.20 to 0.94. The figure does not state the mass flux. Of its two calculated curves, one rises with the flux and one falls, and they fit this program's formulas together only at 100 kg/(m²·s), the lowest flux of those tests. Both lie 7–10% above the formulas there, at every quality. The liquid conductivity most likely explains it: the paper took it from the 2005 ASHRAE Handbook, which was calculated with NIST's REFPROP, and this program takes it from CoolProp. [Shah (2009), Figure 8](https://www.mmshah.org/publications/condensation%20corr%2009.pdf) · [Jung et al. (2004)](https://www.sciencedirect.com/science/article/abs/pii/S0140700703001221) · [Handbook chapter](https://www.nist.gov/publications/chapter-20-thermophysical-properties-refrigerants-ashrae-handbook-fundamentals-2005)

The warning of such a rating states the errors for both refrigerants.

**Liquid R410A against measurements.** Every R410A rating uses the properties of CoolProp. NIST measured the liquid next to saturation, and states an uncertainty below 1% for most conductivities. CoolProp's conductivity is closer to them than that of REFPROP was in 2002. The percentages are mean errors, positive where the calculated value is too high.

| Liquid R410A | Points | Measured | CoolProp 8.0.0 | REFPROP of 2002 |
| --- | ---: | ---: | ---: | ---: |
| Conductivity at 28 °C and 2.18 MPa absolute | 4 | 88.9 mW/(m·K) | −2.6% | +5.0% |
| Conductivity at 43 °C and 2.82 MPa absolute | 5 | 74.8 mW/(m·K) | +1.2% | +12.5% |
| Conductivity at 58 °C and 3.73 MPa absolute | 10 | 66.1 mW/(m·K) | −4.4% | +14.4% |
| Viscosity at saturation, 22–47 °C | 24 | 0.127–0.088 mPa·s | −1.0 to −2.8% | −0.1 to −1.0% |

A conductivity 4.4% too low makes Shah's Regime I film 2.7% too low. [McLinden et al. (2002), Tables 9 and 14](https://doi.org/10.2172/808634)

**What a film error does to a coil.** In a scratch copy of the solver, the film or the friction of slow vapor alone was changed. About 190 random coils, of the kinds described in the [next section](#condensers-with-too-little-refrigerant-flow), were rated at each of five flows. They get 42–95% of the flow that would give each path Regime I at the dew point if all paths shared it equally.

| Change | Heat of a coil, at most | Median where vapor is left at the outlet |
| --- | ---: | ---: |
| Film 10% lower | −3.2% | −0.9 to −1.4% |
| Film 30% lower | −10.9% | −3.5 to −5.2% |
| Film 30% higher | +7.6% | +2.0 to +2.9% |
| Friction halved | ±2.0% | 0.0 to +0.2% |

Where all refrigerant leaves as liquid, a film 10% lower changes the heat by 1.6% at most, with a median of 0.01%, because the tubes that follow make up for it. Halving the friction lowers the pressure loss by a third in the median coil.

**Every span by hand.** A Python script evaluates the published equations apart from the program, with CoolProp properties. It covers 150 ratings: the staggered R134a, R32 and R410A examples in bores of 7.4, 8.0 and 11.7 mm, at up to 17 flows from 0.36 to 1.1 times the flux for Regime I at the dew point. All 15,103 condensing spans are in the expected regime. Their films agree within 0.005%, their heat within 4 × 10⁻¹³, and the pressure loss of a coil within 0.001 Pa.

**No jumps.** As the flow rises, the regimes of a path change at three flows: where a stretch of Regime I opens, where it reaches a quality of 0.99, and where it reaches the dew point. Across each of them the heat of the three examples changes by at most 0.13 parts in a million, and the pressure loss by at most 0.009 Pa of 1.9 to 4.7 kPa, with 4 and with 16 cells per leg. In nine coils with one or two paths, rated at 311 flows each, the heat always rises with the flow.

**Random coils.** 193 coils were rated at each of 15 flows, from 36 to 101% of the flow named above. From 50% all of them rate. At 40% twelve are refused for too little flow, and at 36% it is 74. None fails otherwise. The largest energy residual is 9.3 × 10⁻⁷ of the heat, and the largest momentum residual 0.044 Pa. Another 7,178 random coils at 80–102%, where the regimes change, all rate.

**Mesh.** Three fluids, a serial path and two circuits in both directions, and five flows make 45 cases. With two cells per leg, the heat is within 0.11% and the pressure loss within 0.84% of the values with 64 cells. With 4 to 32 cells the heat is within 0.20% and the loss within 0.71%.

**What the app rates and refuses.** With extrapolation on, automatic selection takes a low-flow model where the bore and the mass flux lie closer to its data. These are the staggered examples in other bores, one path with a dew point of about 40 °C, in steps of 1 kg/(m²·s) from 30 to 260. The columns give R134a / R32 / R410A.

| Bore | Low-flow model up to | Refused above it |
| ---: | --- | --- |
| 6.4 mm | 71 / 68 / 68 | none |
| 7.4 mm | 63 / 59 / 59 | none / none / 60–61 |
| 8.5 mm | 59 / 53 / 53 | none / none / 54–65 |
| 11.7 mm | 52 / 52 / 52 | 53–66 / 53–62 / 53–77 |
| 14.9 mm | 52 / 52 / 52 | 53–75 / 53–70 / 53–87 |

Where both models rate a coil at the change from one to the other, their heat differs by at most 0.002% and their pressure loss by at most 0.6%.

| Test | Evidence | Check |
| --- | --- | --- |
| `published_low_flow_films_are_predicted`, `published_low_flow_r410a_films_are_predicted` | Published | The rated film against the 45 measured R134a films at 75 and 100 kg/(m²·s) and the seven of R410A, with the errors stated in the warning. |
| `published_r410a_liquid_transport_is_close_to_nist_measurements` (properties, native) | Published | CoolProp against the 19 conductivities of the table above and the mean viscosities at six temperatures. |
| `analytical_slow_vapor_film_follows_the_published_equations` | Analytical | Three fluids at three flows: the film and regime of every condensing cell against the equations of the paper. |
| `analytical_ratings_do_not_jump_where_slow_vapor_changes_its_regimes` | Analytical | The order of the regimes as the flow rises, and the heat and pressure loss on both sides of each change. |
| `illustrative_slow_vapor_takes_heat_back_from_warmer_air` | Illustrative | Air heated above the saturation temperature gives heat back in both regimes, and the balance closes. |
| `illustrative_published_ranges_include_slow_vapor_from_100_kg_m2s` | Illustrative | 101 kg/(m²·s) rates with published data ranges only. |
| `analytical_slow_vapor_turns_follow_the_published_regimes`, `analytical_gravity_film_ends_near_the_dew_point` (core) | Analytical | The limits of Regime I at 70 flows and six reduced pressures, and the film of a span across a quality of 0.99. |
| `illustrative_slow_vapor_reports_cite_its_regimes` (reports) | Illustrative | Report and workbook cite the paper of 2022 only where a path has slow vapor. |

**What this does not settle.** The measured films are of two refrigerants at 40 °C, in tubes of 8.38 and 8.8 mm. No R32 film at such flow has been compared here. Shah's paper of 2022 reports a mean deviation of 17.1% over 6,639 points in horizontal tubes at vapor-only Weber numbers above 100, for all its fluids together. [Shah (2022)](https://doi.org/10.3390/inventions7040114) Friction is less certain: at 75 kg/(m²·s) the model gives about twice the highest value measured in the same tube. [Comparison](#low-flow-condenser-pressure-loss-diagnostic) How well a whole coil is predicted at part load needs measurements of a coil.

## Condensers with too little refrigerant flow

In smooth horizontal tubes, Shah's correlation needs a lowest mass flux in every path whose vapor condenses. Below it, the complete R134a, R32 and R410A condensers are not rated. The message gives a refrigerant flow of the whole coil at which the coil rates, the path with too little refrigerant, the mass flux it carries and the one it needs. The limit is the flux where Regime III begins, from Eq. (20) of Shah's paper of 2022. [Lowest mass flux](physics-models.md#lowest-mass-flux-for-condensation)

A flow is named only after the coil has been rated at it. The search corrects each trial by the result of the one before, because the split between parallel circuits changes with the flow.

Every case below is illustrative or analytical. None is compared with a measured coil.

**Rated again at the named flow.** The coils are random smooth-tube condensers for R134a, R32 and R410A with bores of 6.44–14.9 mm and one to four rows of 8–28 tubes. They have one path, equal or unequal circuits, Y-joints, or subcooling circuits. They get 1–54% of the flow that would give each path Regime I at the dew point if all paths shared it equally. The fan and cabinet rows are variants of the bundled examples.

| Coils | Rated at once | Refused, rated at the named flow | Refused, no flow named |
| --- | ---: | ---: | ---: |
| 193 coils at nine flows each | 309 | 1417 | 11 |
| Sized headers | 1 | 95 | 0 |
| Uneven air over the face | 6 | 108 | 0 |
| Two segments, equal split | 11 | 103 | 0 |
| Two segments, pressure-balanced | 11 | 103 | 0 |
| Published data ranges only | 2 | 23 | 0 |
| Fan curve without a cabinet | 9 | 27 | 0 |
| Cabinet, fan in front | 5 | 15 | 0 |
| Cabinet, fan on top | 5 | 15 | 0 |
| Cabinet, fan in front, two segments | 3 | 9 | 0 |

No coil failed at the flow named for it. The named flow is 0.2–2.1% above the lowest one that rates, with a median of 0.7% (94 coils). The 11 refusals without a named flow are of two coils too short for their bore: at the flow that the correlation needs, all their refrigerant would leave as vapor.

**The settled split decides.** The balance of parallel circuits starts from a first guess of the flow split. A trial that gives one path too little does not stop the rating: only the split that the balance settles on is judged. For example, the 8 mm R410A example in circuits of 18 and 6 tubes rates although its first guess is below the lowest flux.

**Time.** A refusal takes 2 to 3 times as long as a rating, and in a cabinet about as long as one, because the trials use the airflow already found. A design study does not search for a flow: the reason of a refused design names the path and its mass flux.

| Test | Evidence | Check |
| --- | --- | --- |
| `analytical_lowest_condensing_flux_keeps_out_shah_regime_iii`, `analytical_dew_point_flux_carries_the_regime_boundary` (core) | Analytical | Just above the limit no quality of 0.01–0.99 is in Regime III, and just below it one is. A path with enough flux for Regime I at the dew point keeps its regime boundary. |
| `illustrative_flow_need_names_the_path_and_the_coil_flow`, `analytical_flow_rounding_goes_up_and_reads_back` (core) | Illustrative, analytical | The wording of the message. A named flow is rounded up to three digits, and reads back as the number that was rated. |
| `analytical_flow_search_ends_just_above_the_lowest_flow`, `analytical_flow_search_names_no_flow_that_did_not_rate` (solver) | Analytical | The search on known curves: within 3% above the lowest flow in at most five trials, and no flow where none rates. |
| `analytical_refusal_names_the_flux_where_shah_regime_iii_begins` | Analytical | R134a, R32 and R410A at 5, 20 and 45 kg/(m²·s): the needed flux against Eq. (20) at the dew pressure of the rated coil, within 0.2%. |
| `illustrative_refused_coils_rate_at_the_flow_they_name` | Illustrative | Published ranges, equal circuits, Y-joints, sized headers, uneven air and two segments: the coil rates at the named flow and not at 3% less, and every path then has the lowest flux. |
| `illustrative_fan_coils_rate_at_the_flow_they_name` | Illustrative | The same for a fan curve and a cabinet. |
| `illustrative_settled_split_decides_instead_of_its_first_guess` | Illustrative | Circuits of 18 and 6 tubes rate, although the balance starts below the lowest flux. |
| `illustrative_coil_that_would_not_condense_names_no_flow` | Illustrative | Two short tubes. |
| `illustrative_refusal_keeps_the_circuit_numbers_of_the_coil` | Illustrative | A subcooling circuit listed first does not shift the named circuit. |
| `illustrative_cancelling_stops_the_search_for_a_flow` | Illustrative | Cancelling after the first rating stops the search. |
| `illustrative_study_names_the_short_circuit_of_a_design` | Illustrative | The reason of a refused design names its circuit and no flow of the coil. |
| `illustrative_refusal_is_shown_in_full_in_the_smallest_window` (desktop) | Illustrative | The whole app without a window: the status bar shows the refusal uncut, and nothing covers it. |

**What this does not settle.** The lowest flux is a limit of the correlation, not of condensation: real coils condense at lower flow too. Shah gives a film for Regime III as well. The program uses it only for R134a inside the dome in 8.30–8.50 mm bores. Grooved tubes use another correlation, which does not have this limit.

## Air film at the airflow of the fans

Automatic selection calculates the air film before the airflow of a cabinet is known, at 60% of the largest flow on each fan's curve. Most coils store the correlation, and every part of the face then calculates its own film during the rating. Some coils would store the number instead, among them those with fouled fins, one louvered row, or flat tubes whose louvers lie outside the Kim and Bullard data. In a cabinet or with an entered face map they store the correlation as well. With even air over the face the number and the correlation give the same rating.

Every case below is illustrative or analytical. None is compared with a measured coil.

**A film for each part of the face against one number.** The command-line program rated each coil twice: with the correlation, and with the film as a number, calculated at 60% of the largest flow on the fan curves. The coils are variants of the bundled fan cabinet, herringbone and flat-tube examples, on the coarse airflow grid with 6 cells per tube length (flat tubes: 24). The fan is in front unless the table says otherwise; the flat tubes have it on top. “Scaled to 60%” means 60% of the airflow and of the refrigerant flow. Fouling is 10⁻⁴ m²·K/W except in the rows named clean. Films are in W/(m²·K), without the fouling, and with the correlation they are the mean over the face.

| Coil | Heat with one number (W) | Heat with the correlation (W) | Change | The number | Film of the correlation |
| --- | ---: | ---: | ---: | ---: | ---: |
| Plain fins, 2 rows | 7889 | 8240 | +4.4% | 50.5 | 57.7 |
| The same with a duct of 20 Pa·s²/m⁶ | 7555 | 7753 | +2.6% | 50.5 | 54.8 |
| The same with a duct of 60 Pa·s²/m⁶ | 7006 | 7020 | +0.2% | 50.5 | 50.8 |
| The same with a duct of 120 Pa·s²/m⁶ | 6413 | 6296 | −1.8% | 50.5 | 47.2 |
| Plain fins on an inline bank ¹ | 8283 | 8326 | +0.5% | 62.8 | 63.9 |
| Louvered, 2 rows | 8646 | 8734 | +1.0% | 85.8 | 96.3 |
| Louvered, 1 row, clean ¹ | 6292 | 6598 | +4.9% | 84.2 | 97.0 |
| Louvered, 1 row ¹ | 6273 | 6577 | +4.8% | 84.2 | 97.0 |
| Slit, Wang 2001 | 8737 | 8826 | +1.0% | 78.6 | 89.1 |
| Slit, estimate | 8621 | 8728 | +1.2% | 75.7 | 84.3 |
| Herringbone | 3173 | 3224 | +1.6% | 69.8 | 73.1 |
| Herringbone, drawn circuit, clean | 3316 | 3370 | +1.6% | 69.8 | 73.0 |
| Herringbone, drawn circuit | 3307 | 3362 | +1.7% | 69.8 | 73.0 |
| Two segments, plain fins | 17096 | 16416 | −4.0% | 67.0 | 57.7 |
| Flat tubes, 25° louvers | 6190 | 6191 | +0.01% | 96.5 | 106.3 |
| Flat tubes, 30° louvers, clean ¹ | 6193 | 6194 | +0.01% | 117.9 | 142.4 |
| Flat tubes, 30° louvers ¹ | 6193 | 6194 | +0.01% | 117.9 | 142.4 |
| Box on the coil: plain fins | 7535 | 7925 | +5.2% | 50.5 | 58.7 |
| Box on the coil: plain fins, inline ¹ | 7906 | 7957 | +0.6% | 62.8 | 64.1 |
| Box on the coil: louvered, 1 row, clean ¹ | 5974 | 6303 | +5.5% | 84.2 | 98.8 |
| Box on the coil: louvered, 1 row ¹ | 5956 | 6283 | +5.5% | 84.2 | 98.8 |
| Top fan: plain fins | 18364 | 18726 | +2.0% | 44.6 | 54.4 |
| Top fan: louvered | 19329 | 19485 | +0.8% | 65.1 | 89.7 |
| Top fan: slit | 19222 | 19298 | +0.4% | 68.6 | 84.0 |
| Top fan scaled to 60%: plain fins | 11646 | 11644 | −0.02% | 60.8 | 61.7 |
| Top fan scaled to 60%: louvered | 11700 | 11670 | −0.3% | 49.3 | 60.7 |
| Top fan scaled to 60%: slit | 11686 | 11656 | −0.3% | 51.4 | 65.2 |

¹ With a known coil pressure drop, because no correlation gives one for these fins.

Where the fans settle above 60% of their largest flow, one number is too low, and below that too high. The two segments are a different case: their number was calculated with the airflow of both over the face of one. On the two scaled coils with cut fins, the film rises and the heat still falls by 0.3%. Their liquid leaves through the rear row, and better transfer in the front row warms the air that reaches it. Raising the number to the same mean lowers the heat of these coils too, by 0.4%.

**Checks that hold for any correlation.**

- **No fouling.** A fouling of 10⁻¹² m²·K/W is far below a millionth of the film resistance, so it should change nothing. On these 11 kinds of coil it moves the heat of clean fins by at most 0.02%. The rest comes from the outlet air pressure, which is not predicted for fouled fins, and on flat tubes with 25° louvers from the other film correlation. Coils without a predicted pressure drop when clean do not change at all.
- **Each lane against a separate coil.** The film of a face lane equals the film that the selector calculates for a flat coil without a cabinet whose whole face gets exactly that lane's air. The two agree to the last digit on 11 kinds of coil, clean and fouled.
- **Even face map.** It gives the rating with the stored number, within 10⁻⁹.

**Faces with almost no air.** The louvered and slit equations stop at a collar Reynolds number of 150. A box against the coil or a badly placed fan can leave part of the face below that. Coils that need the film alone are rated there, with the film at 150 for those lanes and their real Reynolds number in the list of extrapolations. Clean louvered or slit fins on two or more rows need the pressure drop as well, so they still stop there.

| Test | Evidence | Check |
| --- | --- | --- |
| `analytical_vanishing_fouling_keeps_the_heat_of_clean_fins_in_a_cabinet` | Analytical | Plain, louvered and slit fins and two segments: 10⁻¹² m²·K/W keeps the heat within 0.05%, 10⁻⁴ lowers it, and the rating says that the pressure drop is that of clean fins. |
| `illustrative_face_lanes_have_the_film_of_a_coil_with_their_own_air` | Illustrative | Fouled louvered fins, one louvered row, and flat tubes with 25° and 30° louvers: lane films against separate coils, within 10⁻¹². |
| `analytical_uniform_face_map_keeps_the_film_calculated_for_the_whole_face` | Analytical | Five coils: even map, stored number, entered number under a map, and stated correlation give the same heat within 10⁻⁹. |
| `illustrative_entered_film_stays_fixed_and_a_fan_curve_flags_it` | Illustrative | An entered film stays the same on every lane. The warning appears with a fan curve only. |
| `illustrative_lanes_with_little_air_keep_the_least_film_of_cut_fins` | Illustrative | A twentieth of the mean flow on part of the face: extended ratings list it, published ones stop, and clean two-row louvers stop in both. |
| `illustrative_wet_one_row_louver_follows_a_face_map` | Illustrative | One louvered row that condenses water from the air uses the film of each lane as its sensible film. |
| `illustrative_fan_without_a_cabinet_still_needs_a_predicted_pressure_loss` | Illustrative | Without a cabinet, a fan curve is still refused for fouled fins and one louvered row. |
| `illustrative_reports_name_a_film_without_a_pressure_loss` (reports) | Illustrative | The workbook names each correlation, gives each film once, and lists friction only where a pressure drop is predicted. |

**Wet water coils of four rows.** The wet correlation of Wang et al. is for plain fins on a staggered bank, so automatic selection takes it only there. 48 illustrative wet coils are all rated: one to six rows, plain, louvered and slit fins on a staggered bank and plain fins on an inline one, each with even and uneven air. The unit test `illustrative_water_coil_switches_to_wet_rating_below_the_dew_point` covers it. Herringbone fins have no wet model.

**What this does not settle.** The fans find their airflow with the pressure drop of clean fins. Real fouling narrows the passages, so the real airflow and heat are lower than calculated. How much lower needs a measured pressure drop of the fouled coil, which can be entered in the cabinet.

## Circuit edits that keep the editor open

In the circuit editor, **Earlier** and **Later** are off where the layout rules leave no such move, and the two inlet loss coefficients stay at zero or more. So no press can leave a layout that the page cannot show. Analytical: no coil is rated or measured here.

**Random edits.** 4,000 random coils of 1–5 rows and 2–24 tubes per row, some with Y-joints or subcooling circuits, with 25 edits each.

| Earlier and Later | Number |
| --- | ---: |
| Presses | 24,985 |
| Left a layout that the page could not show | 0 |
| Moved the hairpin and kept the rules | 8,166 |
| Refused, layout unchanged | 16,819 |

A second set of layout rules, written without the program's code, agrees with every move and with every refusal, on all 100,000 edits. [Joints between circuits in different rows](#joints-between-circuits-in-different-rows)

**Tidy hairpin order** was used 12,443 times among these edits. It never lengthened the tubing at the header end, the Y fitting included, and using it again changed nothing.

**Random presses on the page.** The tests inside the desktop program draw the circuit editor without a window and work it with a pointer. In one long run, 40,000 random presses, drags and typed numbers on 200 coils changed the layout 2,068 times, and it stayed valid each time.

| Test | Evidence | Check |
| --- | --- | --- |
| `analytical_hairpins_shift_only_where_the_rows_stay_in_order` | Analytical | Every hairpin of coils with 1–4 rows, with and without Y-joints and subcooling circuits, one place earlier and later. It moves where its neighbour is in the same row, or where the two are the whole circuit. Moving back restores the layout, and a refused move changes nothing. |
| `analytical_earlier_and_later_leave_a_layout_the_page_shows` (desktop) | Analytical | Four circuits on 2 rows × 16 tubes. **Later** on the last hairpin of row 1 changes nothing, and its hover text names the row of the next hairpin. Within the row both buttons work. |
| `analytical_loss_coefficients_stay_at_zero_or_more` (desktop) | Analytical | Both coefficients of a Y-joint end at zero when dragged below it, or entered as −2, infinity or not a number. |
| `analytical_random_presses_never_lock_the_circuit_editor` (desktop) | Analytical | 2,400 random presses, drags and typed numbers on 24 coils keep the layout valid. |

## Y-joints clear of other parts

The circuits of generated Y-joints are arranged so that their return bends and fittings run through no other part. Coils whose joined tubes are far apart are exported too, and the parts that meet in other layouts are listed. Illustrative and geometric: no coil was built or measured. [What is drawn](project-format.md#step-geometry)

**Generated coils.** 1,476 random coils of 1–6 rows and 4–40 tubes per row, with tubes of 5–15.88 mm and 2–16 paths joined in pairs, some of them tapered or with subcooling circuits. A separate check puts points on the surface of every body and measures how deep they lie in the others.

| Joints | Coils | Export stopped | Parts in each other |
| --- | ---: | ---: | ---: |
| After a middle row | 361 | 0 | 0 |
| After a middle row, with subcooling circuits | 254 | 0 | 0 |
| At the outlet | 629 | 0 | 0 |
| At the outlet, with subcooling circuits | 232 | 0 | 0 |

Another 10,080 coils without Y-joints have no such parts.

**Circuits joined and edited by hand.** Illustrative. Some layouts cross circuits in ways that no order of hairpins solves, so the export lists the parts that meet.

| Edits | Coils | Parts in each other | After **Tidy hairpin order** on every circuit |
| --- | ---: | ---: | ---: |
| Neighbouring circuits joined, hairpins at a circuit's edge given to the one beside it | 900 | 310 | 75 |
| Any two circuits joined, hairpins moved and turned at random | 600 | 254 | 86 |

The export lists every pair that the separate check finds, 1,284 in all. It also lists eight that the check misses, and all are real. Seven overlap by 0.02–0.37 mm, which points 0.1 mm apart confirm. In the eighth the stem of one joint lies exactly on a branch of another, which points on the surface cannot show: Open CASCADE gives the whole stem as their common volume.

**Independent CAD check.** 48 further coils, 29 generated and 19 edited by hand, were exported with the command line and read with Open CASCADE 7.8. All 3,288 solids are valid. Two bodies count as running through each other when their surfaces cross or mesh points of one lie inside the other. Contacts end to end, as between a bend and its tube, are set apart. Open CASCADE finds the same 23 pairs as the export lists, and none in the generated coils. The common volume alone is not enough: it can come out empty for bends that lie in one plane.

**Ratings.** The order of the hairpins hardly matters for the rating. 1,083 random illustrative condensers were rated in two arrangements that lead the refrigerant through the same tubes another way. Their heat differs by −1.31 to +1.66% and their refrigerant pressure loss by −3.40 to +1.30%, by less than 0.1% in 98% and 96% of the coils.

| Test | Evidence | Check |
| --- | --- | --- |
| `analytical_generated_y_joints_join_neighbouring_tubes` | Analytical | Coils of 1–4 rows with two or three hairpins per circuit and row, joined after every middle row and at the outlet, with and against the air. The paths of each joint end one tube apart, every U-joint within a row joins neighbouring tubes, and each path keeps its tubes and the order of its rows. |
| `analytical_generated_y_joints_run_through_no_other_part` | Analytical | 174 coils with 9.52 and 7 mm tubes, some with subcooling circuits: every solid is closed and no two meet. |
| `analytical_y_joints_of_distant_tubes_are_drawn` | Analytical | Circuit 1 joined at the outlet to each other circuit, in 264 coils: three closed solids per joint, and nothing meets. |
| `analytical_parts_that_run_through_each_other_are_listed` | Analytical | A crossing arrangement, built by hand on 3 rows × 8 tubes. The U-joint from position 5 to 8 of row 3 and branch 2 of the Y-joint are listed, more than 4 mm into each other. After tidying, nothing is. |
| `analytical_gaps_between_straight_tubes_are_exact`, `analytical_gaps_between_bends_are_exact` | Analytical | Parallel, crossing, nested and neighbouring tubes and bends against their exact gaps, within 0.01 mm, also after a turn of the coil. |
| `analytical_the_lowest_clear_height_is_taken` | Analytical | A level tube over a bend takes the lowest height that clears it, or the one with the widest gap. |
| `analytical_two_segments_and_flat_tubes_are_drawn` | Analytical | Two slabs side by side, 50 mm apart, have bends in each other, which are listed. 120 mm apart, stacked or in a V they do not. |
| `analytical_summary_says_which_circuits_have_parts_in_each_other` (io) | Analytical | The note counts the pairs, names their circuits and gives the advice that fits. |

## Subcooling circuits that settle slowly

In coils with subcooling circuits in the air inlet row, the liquid header can settle slowly: the subcooling circuits warm the air of the circuits that feed them. The rating then repeats the other circuits with a step that speeds up the settling. Illustrative; no measured coil with subcooling circuits has been compared. [Model](physics-models.md#subcooling-circuits-after-a-liquid-header)

**Random coils.** Condensers with R410A, R32 or R134a in plain or grooved tubes of 5–9.52 mm, some with Y-joints or sized headers, and one-hairpin subcooling circuits in the air inlet row. As a separate check, a plain loop without this step rated the same coils.

| Coils | Drawn | Rated | Needed more than eight ratings of the plain loop | Ratings of the plain loop | Ratings with the step | Largest difference in heat |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 2–5 rows, up to ten subcooling circuits, air at 0.5–3.5 m/s | 900 | 734 | 33 | 9–26 | 10–14 | 7.1 × 10⁻⁷ |
| 4–8 rows, nearly all of row 1 subcooling, air at 0.2–1.2 m/s | 350 | 260 | 15 | 9–20 | 10–14 | 4.7 × 10⁻⁷ |

The other 946 rated coils need eight ratings at most, and give the same heat and outlet enthalpy in every digit. The 256 coils that are not rated stop with either loop: 252 leave the data of the condenser models, and four stop in another part of the solver.

**Coils chosen to settle slowly.** Illustrative. Another 1,200 grooved R410A coils, two to eight rows deep, in air as slow as 0.25 m/s. The plain loop needs up to 61 ratings for them, and the program at most 16. 1,189 are rated. The other 11 stop with either loop: ten coils of eight rows because the air between their rows does not settle in 80 sweeps, and one of six rows because its circuit outlet pressures still differ by 0.103 Pa.

**A study with one circuit.** Illustrative: a grooved R410A coil of 3 rows × 16 tubes with two subcooling circuits at the bottom of row 1, studied with one, two and four other circuits. The values are heat, refrigerant pressure loss and outlet subcooling.

| Design | Result |
| --- | --- |
| Open design, four circuits | 4983 W, 1.55 kPa, 6.2 K |
| One circuit | 5194 W, 72.8 kPa, 9.8 K |
| Two circuits | 5160 W, 9.84 kPa, 10.0 K |
| Four circuits | Equal to the open design |

| Test | Evidence | Check |
| --- | --- | --- |
| `illustrative_slowly_settling_liquid_headers_are_rated` | Illustrative | Grooved R410A coils of 2 rows × 24 tubes with six circuits and three subcooling hairpins, and of 3 × 8 with one and three in slow air. Both need more than eight ratings of the other circuits. The heat of the other circuits takes the refrigerant to the liquid that feeds the subcooling circuits within 3 × 10⁻⁶ of the coil heat, and the energy residual is below 2 × 10⁻⁶. |
| `analytical_generated_circuits_keep_subcooling_circuits` (studies) | Analytical | Designs of one, two and three circuits keep the same two subcooling circuits. |

## Slit fins on tubes of about 7 mm and larger

Slit fins on tubes of about 7 mm and larger use the dry film and friction of Wang, Lee and Sheu (2001). Smaller tubes use an [estimate from eight coils with 5.2 mm tubes](#louvered-and-slit-fins-from-their-dimensions). [Equations and limits](physics-models.md#louvered-and-slit-round-tube-fins)

**Against the paper's coils.** Measured, but not independent: the equations were fitted to these six coils with 7.6 mm collars and to 50 others. The points are read from the small graph of Fig. 2. That graph counts about a third more fin area than the uncut sheet, so its values are multiplied by 1.32–1.33. The factor comes from Figs. 3, 4 and 6 of the paper, not from the equations.

| Quantity | Collar `Re` | Points | Mean error | Mean absolute error | Largest error |
| --- | --- | ---: | ---: | ---: | ---: |
| Air film | 250–5700 | 51 | +3.6% | 10.0% | 42.3% |
| Air film | 600–3100 | 23 | +2.2% | 6.1% | 28.5% |
| Friction | 250–5700 | 44 | −0.4% | 7.6% | 22.3% |
| Friction | 600–3100 | 18 | +1.6% | 5.0% | 16.1% |

**The gain over plain fins.** Measured, with two of the same coils. Figs. 3 and 4 give the conductance of slit and plain coils of two rows against the friction power, both per core volume, so the counted area cancels. At equal friction power the slit fins conduct more heat by:

| Fin pitch | Face velocity of the slit coil | Measured | Wang, Lee and Sheu | Estimate for small tubes |
| --- | ---: | ---: | ---: | ---: |
| 1.2 mm | 0.5 m/s | +2% | +3% | +41% |
| 1.2 mm | 1.2 m/s | +25% | +29% | +37% |
| 1.2 mm | 1.7 m/s | +36% | +35% | +36% |
| 1.2 mm | 2.7 m/s | +41% | +41% | +35% |
| 1.2 mm | 3.8 m/s | +39% | +45% | +34% |
| 1.8 mm | 0.5 m/s | +50% | +25% | +34% |
| 1.8 mm | 1.2 m/s | +57% | +48% | +32% |
| 1.8 mm | 1.6 m/s | +56% | +54% | +31% |
| 1.8 mm | 2.7 m/s | +50% | +60% | +31% |
| 1.8 mm | 3.8 m/s | +43% | +64% | +31% |

From about 1 m/s the conductance of the two slit coils is 4.0% off on average and 9.1% at most, against 9.9% and 15.8% with the estimate. At 1.8 mm pitch the slit correlation is 18% low at 0.5 m/s. At 3.8 m/s it is 8% high, while the plain one is 6% low. The face velocities follow from the Reynolds numbers of the same points in Fig. 2.

**Tubes of 5 mm.** Measured. On the eight coils of Nasuta (2017) the 2001 equations give 38.5% too little air pressure drop on average and 56% at worst, and all 24 points are more than 15% low. The thesis reports 37% too little with other software. The estimate is 8.1% off on average there, so tubes with collars below 6.8 mm keep it.

**Where slit fins come out below plain ones.** Illustrative. Rated at 1–3 m/s with 1–6 rows and three fin pitches, 54 cases per coil:

| Tubes and pitch | Slits per row, width × height | Pressure loss over plain fins | Cases below plain |
| --- | --- | ---: | ---: |
| 7.37 mm, 21 × 12.7 mm | 6, one side, 1 × 1 mm | 0.79–1.18 | 41 |
| 7.3 mm, 21 × 18.2 mm | 7, one side, 1 × 1 mm | 1.00–1.51 | 0 |
| 9.52 mm, 25.4 × 19.05 mm | 4, one side, 2.2 × 0.99 mm | 0.88–1.30 | 19 |
| 9.52 mm, 25.4 × 22 mm | 4, one side, 2.2 × 0.99 mm | 0.95–1.40 | 5 |
| 9.52 mm, 25.4 × 22 mm | 6, one side, 1 × 1 mm | 0.92–1.54 | 13 |
| 16 mm, 38 × 33 mm | 3, one side, 2.2 × 0.99 mm | 1.21–1.95 | 0 |

The first row has the pitch of the paper's own coils. With their strips, on both sides, the calculated loss is 1.5–2.3 times that of plain fins. The other values below one are within the scatter of the two correlations. Each such rating carries a warning.

**The bundled water coil.** Illustrative. The [dry plain-fin water coil](../examples/dry-predicted-airside.thermocoil.json) with 5 slits per row, 1.1 mm high and 1.5 mm wide, at collar `Re` 2621:

| Rows | Model | Heat to air (W) | Air film (W/(m²·K)) | Air pressure loss (Pa) |
| ---: | --- | ---: | ---: | ---: |
| 4 | Estimate for small tubes | 4747.13 | 93.85 | 73.03 |
| 4 | Wang, Lee and Sheu | 4735.98 | 92.12 | 51.42 |
| 1 | Estimate for small tubes | 2652.99 | 100.06 | 18.80 |
| 1 | Wang, Lee and Sheu | 2671.79 | 101.54 | 14.74 |

From 4 to 64 cells per leg the four-row heat moved from 4735.51 to 4736.10 W, and the last doubling changed it by 8.3e−6. Energy residuals stayed below 1e−10 W. Plain fins lose 52.45 Pa on the four-row coil, so this rating warns.

| Test | Evidence | Check |
| --- | --- | --- |
| `measured_7_mm_slit_coils_match_their_correlation` (solver, airside) | Measured, same data as the fit | The first table above. |
| `measured_gain_of_slit_over_plain_fins_follows_the_paper` | Measured, same data as the fit | The second table. |
| `measured_slit_coils_bound_the_film_estimate_and_friction` | Measured | Both models on the 5.2 mm coils. |
| `analytical_slit_equations_match_the_printed_form` | Analytical | Eqs. (1)–(15), restated as sums of logarithms, within 1e−11 for 1, 2, 3 and 6 rows and strips on one and both sides. |
| `analytical_slit_film_and_friction_have_no_jump` | Analytical | Around `Re` 630, 700 and 770, and where the slit width equals the height. |
| `analytical_slit_shape_and_count_are_held_outside_the_tests` | Analytical | The held values, and the entered ones in the excursion list. |
| `analytical_one_sided_slits_on_small_tubes_are_flagged` | Analytical | The slit height limit below 8 mm collars, and friction below plain fins. |
| `illustrative_slit_fins_select_by_tube_size_and_slit_width` (solver, selection) | Illustrative | Which model is chosen in published and extended mode, and the reason given when none is. |
| `illustrative_louvered_and_slit_fins_rate_from_their_dimensions` (solver, ratings) | Illustrative | Complete ratings with their notes, in series and with parallel circuits. |
| `illustrative_slit_fins_ask_for_the_width_and_keep_it_unknown_at_zero` (desktop program) | Illustrative | The drawn inputs. |
| `analytical_slits_saved_before_the_width_was_added_open_and_save_unchanged` (core) | Analytical | Project files without the slit width. |

## Design studies that outlast a crash

A program error (a Rust panic) in one design of a study fails that design only. The design gets the error as its reason, and the study goes on.

**A crash in one design.** Illustrative; no measured data. Five water coils of two circuits differ only in inlet pressure, and a property provider made for the test panics some way into the circuits of one of them:

| Crash | Result |
| --- | --- |
| In one design, while screening | The study ends, with one, two or five designs rated at once. The other four designs, their confirmation and the open design equal a study without the crash |
| In one design, while confirming on the finer mesh | The study ends. Every other result is equal, and another design is recommended |
| In the open design | The study ends. The open design and the equal level fail, and the other four designs are equal |

A study with a crash can also be stopped. It then continues from its saved results to the same report as an uninterrupted study.

**Inside a cabinet rating with native CoolProp.** Illustrative. The bundled `r410a-front-fan-cabinet`, on the coarse grid with four cells per leg, was studied at four inlet humidities with native refrigerant and humid-air properties. A panic was forced at 5%, 50% and 95% of one design's air-property calls. Each study ended, and the other three designs and the open design equaled the undisturbed run in every digit. These crashes left nothing behind in the native states that the designs share.

**Do ratings crash by themselves?** None did. From the 57 bundled examples, 990 random studies varied one to four variables each over ranges far wider than useful, a fifth to five times most values, with cabinets on the coarse grid. Of 21,599 designs, 7,966 were rated and 13,633 failed with an ordinary reason. The search is no proof. It also stopped 104 of the studies while they ran, and each ended within 0.1 s. In separate trials the slowest stop took 1.2 s, in a study with native CoolProp.

**What the app shows.** The results page was drawn without a window for a study with one crash while screening and one while confirming. Both designs carry the error as their reason. The standing of a design and the count of designs that meet the limits follow the confirmed rating, also for a design that misses a limit only on the finer mesh.

**What still ends the program.** A fault inside the native CoolProp library, a stack overflow or running out of memory is not a panic and cannot be contained this way.

| Test | Evidence | Check |
| --- | --- | --- |
| `illustrative_a_design_that_crashes_is_reported_and_the_others_are_rated` (solver, studies) | Illustrative | The design that a clean study recommends crashes. It fails with the reason and is not recommended; the rest equals the clean study with one, two and five workers. |
| `illustrative_a_crash_of_the_open_design_fails_only_that_design` | Illustrative | The open design and the equal level fail; the others are rated. |
| `illustrative_a_crash_while_confirming_a_design_fails_only_that_design` | Illustrative | A crash on the finer mesh only. |
| `illustrative_a_study_with_a_crash_stops_and_continues` | Illustrative | The crashed design counts as done and is saved with the finished ones. A stopped study continues to the same report. |
| `analytical_a_crash_becomes_the_reason_that_a_design_failed` (solver) | Analytical | Panics with fixed text, formatted text and no text; a crash while a design is built. |
| `illustrative_the_confirmed_rating_decides_how_a_design_stands` (desktop program) | Illustrative | The texts of the drawn results page for a design that is confirmed, misses a limit on the finer mesh, or fails there. |

The first four run on a thread of their own and fail after a minute, so a hang cannot stall the test suite.

## Reports that show extrapolations and the real status

Reports, workbooks and study tables list every extrapolation of a rating, name the real status of the solver, and round their values to the digits that mean something.

**Every bundled example.** Illustrative; no measured data. All 57 examples were rated and exported, and a separate script compared the HTML and XLSX files with the JSON rating of the same run:

| Check | Result |
| --- | --- |
| Results in the HTML against the full values in the workbook | 6,242 numbers agree within their rounding |
| Extrapolations in the HTML, the workbook and the JSON | The same 10 entries in five examples; the other 52 state that none was recorded |
| Page structure | Every tag closed in order, no nonfinite number |
| `warnings` and `extrapolations` in four study CSV files against the study JSON | Equal for all 88 rated designs, blank for the three that failed |

The illustrative `grooved-r410a-condenser` shows it. Its report gives 3956 W and lists: grooved-tube friction at a Reynolds number of 181,208–186,196 where the data ends at 80,000, convection in the same range where it ends at 40,000, and convection at a Prandtl number of 1.10–2.42 where the data covers 5.38–7.33.

**Solver status.** A rating can be accepted short of its tolerance in four places: the cabinet airflow, its exchange with the coil, a pressure-balanced segment split and the tubes of a flat-tube pass. No bundled example ends in one, so the tests set these results by hand.

**Accuracy statement.** The report says that correlation errors are often 10–20%. [Shah (2009)](https://www.mmshah.org/publications/condensation%20corr%2009.pdf) gives a mean deviation of 14.4% against its own data. Against measurements, the [grooved-tube correlations](#inner-grooved-tubes) here deviate by 9–15% for the condensation film and 10–22% for two-phase friction, and the air film by 16% on [Saglia's coil](#published-plain-fin-coil-campaign).

| Test | Evidence | Check |
| --- | --- | --- |
| `analytical_exports_list_every_extrapolation` (I/O, reports) | Analytical consistency | Each entry of a rating is a row of the HTML table and of the **Extrapolations** sheet; the workbook still restores its project; the study CSV repeats the warnings and entries of each design. |
| `illustrative_cabinet_report_draws_the_face_velocity` (I/O, reports) | Illustrative | A cabinet rating marked as unsettled says so in the HTML and the workbook. |
| `analytical_figures_keep_whole_units_and_drop_noise` (I/O) | Analytical | Rounding keeps whole units, entered values and small residuals. |
| `analytical_status_names_what_was_accepted_short_of_its_tolerance` (solver) | Analytical | The status names each balance accepted on a wider tolerance. |
| `illustrative_flat_tube_cabinet_lists_louver_flow_outside_its_data` (solver, cabinet) | Illustrative | A flat-tube coil with a slow fan takes its air pressure loss at a louver Reynolds number of 93.1, below the 100–600 of Kim and Bullard. The rating lists it, and published applicability refuses it. |

## Plate-fin efficiency by Schmidt's formula

Dry round-tube coils use [Schmidt's formula](physics-models.md#plate-fin-efficiency) for the efficiency of their plate fins. A plate fin spreads out from its tube, so more of it lies far from the tube than in a straight strip of constant width, the simpler model that is often used. This section shows how far each of the two is from an exact solution.

**Against two-dimensional conduction.** Analytical, no measured data. `python tools/verify-plate-fin-efficiency.py --range` solves one repeating cell with finite elements. It needs numpy and scipy. Aluminum at 193 W/(m·K):

| Bank | Tube pitches (mm) | Collar (mm) | Sheet (mm) | Film (W/(m²·K)) | Exact | Schmidt | Straight strip |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Staggered | 25.4 × 22.0 | 9.76 | 0.12 | 45 | 0.8684 | −1.7% | +8.4% |
| Staggered | 25.4 × 22.0 | 9.76 | 0.12 | 90 | 0.7703 | −2.5% | +15.5% |
| Staggered | 21.0 × 18.2 | 7.20 | 0.10 | 60 | 0.8354 | −2.0% | +10.9% |
| Staggered | 21.0 × 18.2 | 7.20 | 0.10 | 120 | 0.7212 | −2.6% | +20.0% |
| Staggered | 21.0 × 12.7 | 7.20 | 0.10 | 60 | 0.9039 | −0.9% | +6.0% |
| Inline or one row | 25.4 × 22.0 | 9.76 | 0.12 | 45 | 0.8639 | −2.1% | +8.9% |
| Inline or one row | 25.4 × 22.0 | 9.76 | 0.12 | 90 | 0.7639 | −3.3% | +16.5% |
| Inline or one row | 21.0 × 12.7 | 7.20 | 0.10 | 60 | 0.8848 | −1.0% | +8.3% |
| 84 staggered cells | `P_l/P_t` 0.55–1.2 | 0.25–0.42 `P_t` | 0.10 | 15–140 | — | −3.4 to −0.1% | +0.9 to +52% |
| 84 inline cells | `P_l/P_t` 0.55–1.2 | 0.25–0.42 `P_t` | 0.10 | 15–140 | — | −4.4 to +1.6% | +1.7 to +52% |

**Against measured coils.** The choice rests on the conduction comparison above, not on these two coils:

| Comparison | Straight strip | Schmidt |
| --- | ---: | ---: |
| Taylor Coil C, heat to air | +17.49% | +10.50% |
| Saglia, effective film at 0.82 m/s | +43.8% | +33.1% |
| Saglia, effective film at 1.56 m/s | +7.3% | −3.2% |
| Saglia, effective film at 2.71 m/s | −13.8% | −24.2% |
| Saglia, seven points, mean bias and RMSE (W/(m²·K)) | +0.884, 6.673 | −4.131, 9.125 |
| Saglia, seven points, MAPE | 14.74% | 16.25% |

With Schmidt's formula Coil C comes closer. Saglia's film comes closer at low speed and moves away at high speed, so its overall error grows. The predicted film rises less with speed than the measured one, which the fin efficiency cannot correct.

**Effect on a coil.** In 27 of the 57 bundled examples, the heat with Schmidt's formula differs from that with a strip by −7.4 to +0.2%. Heat falls less than the fin efficiency, because the tube side and the remaining temperature difference also limit it. A condenser that already subcools its refrigerant mostly loses subcooling. The other 30 examples, among them every wet, bare and flat-tube coil, do not use this formula.

| Test | Evidence | Check |
| --- | --- | --- |
| `analytical_plate_fins_follow_two_dimensional_conduction` (solver, dry fins) | Analytical | The eight cells above lie 0.8–3.4% below the finite-element values. |
| `analytical_one_row_is_a_rectangle_however_it_is_arranged` | Analytical | One staggered row gives the inline value. |
| `analytical_more_sheet_per_tube_lowers_the_efficiency` | Analytical | A measured pack of nominal size changes nothing, a larger one lowers the efficiency, and a corrugated sheet equals its unfolded flat one. |
| `analytical_limits_of_the_fin_efficiency` | Analytical | One at zero film, near zero at a very high one, and the entered value for supplier data. |

The efficiencies of all 10,820 cells in the 27 examples were also recomputed from their inputs outside the solver, and agree within 3 × 10⁻¹⁶.

## Shortcuts in cabinet ratings

Several shortcuts make [cabinet ratings](physics-models.md#calculated-cabinet-airflow) faster. They change how a rating is reached, not its equations or its closure tolerances. The cases are illustrative or analytical; no measured data is compared.

| Test | Evidence | Check |
|---|---|---|
| `analytical_equal_streams_mix_without_rounding` (solver, face lanes) | Analytical | Streams of one state mix to that state exactly; streams of one humidity ratio keep it and conserve enthalpy to 1e-14; two humidity ratios mix to their weighted mean. |
| `analytical_real_gas_pressure_drop_needs_one_provider_state` (solver, airside) | Analytical | With a compressible test gas, the air pressure change satisfies the loss at the gas's own outlet volume within 2e-8 Pa, from one state solve. |
| `analytical_ratings_share_the_cores_evenly` (solver, threads) | Analytical | One of 12 cores' ratings uses 12 threads, each of two 6, and each of many 1; a rating that panics leaves its share. |
| `illustrative_the_open_design_is_rated_once` (solver, studies) | Illustrative | A study level equal to the open design takes the baseline result without another property solve; any other level is rated. |
| `analytical_native_single_phase_enthalpy_solve_matches_coolprop` (properties, native) | Analytical consistency | R410A, R32 and R134a at 0.6-3.15 MPa absolute, 60 J/kg to 45 kJ/kg outside saturation: temperature within 1e-6 K and density, entropy, viscosity, conductivity and heat capacity within 1e-6 of CoolProp's own solve. Nothing is returned inside the boundary margin, in the two-phase region, at 0.95 of the critical pressure, or for water. |

## Air film chosen from the fan curve

`analytical_fan_curve_airflow_chooses_the_air_film_without_a_stored_airflow` (solver, selection) sets the stored airflow of the illustrative R32 fan condenser to zero, as a mass flow and as a volume flow of 0 m³/s. Automatic selection still chooses Wang et al. (2000), leaves the project unchanged, and the rating gives the identical duty to the original, since the fan curve sets the airflow.

`illustrative_fan_cabinet_pair_needs_no_stored_airflow` (solver, coil segments) rates two facing U coils under a top fan with a stored airflow of zero. The rating, the mesh check and a design-study candidate give the same duty as the project with its stored airflow.

## Fan power, shared ducts, segment means and applicability

These checks cover inputs where a plausible shortcut would give a wrong result. All cases are illustrative or analytical; none compares with measured data.

| Check | Test | Evidence |
| --- | --- | --- |
| Fan efficiency stays at or below 100% between two valid points | `analytical_fan_power_interior_minimum`, `illustrative_r32_fan_with_impossible_interior_efficiency_is_rejected`, `analytical_operating_point_never_exceeds_shaft_power` | R32 condenser fan curve (0.40 m³/s, 61 Pa, 27 W) and (0.62 m³/s, 8 Pa, 6 W): both points hold (η = 0.90 and 0.83), but the margin `P − Q p` is least at 0.524717 m³/s, where η = 1.076 by hand. The input check rejects the curve. With 40 W and 20 W the same case rates below 100%. The accepted point and every cabinet fan are checked again. |
| Fans that share a duct see the loss of the whole airflow | `illustrative_unequal_fans_common_duct` | Front-fan cabinet, 8.5 mm bore, published range, coarse grid, 0.12 m deep, two 0.33 m fans at (0.19, 0.18) and (0.55, 0.37) m, 0.09 m hubs, K = 30 Pa·s²/m⁶. Fan flows 0.4299 and 0.5171 m³/s. The loss each fan sees, its rise less its static pressure, is 25.595 Pa for both and equals `s K (ΣQ)²`. A law on each fan's own flow would give 21.10 and 30.52 Pa. Largest per-fan residual 3.4 × 10⁻⁵ Pa. Equal flows keep `K (N Q)²`. |
| The wet contact of two segments is an area mean | `illustrative_unequal_bare_segments_wet_area` (native CoolProp) | `r32-wet-full-evaporator` beside a 32 m bare segment, 0.05 m gap, refrigerant × 2, dry air × 3. Segments alone: 64.95% and 32.33% wet on 0.4021 and 0.8042 m². The coil reports the area mean, 43.20%, within 10⁻¹². Fin wet area and efficiency are weighted by fin area; a bare segment adds none. |
| The coil loss in a cabinet respects the range of its correlation | `illustrative_cabinet_prescribed_film_wang_bounds` | Front-fan cabinet, 8.5 mm bore, coarse grid, prescribed 50 W/(m²·K) film. With K = 600 the face velocities stay below 0.55 m/s on average and the correlation covers them. With K = 2500 and a first fan point at 0.05 m³/s, published applicability stops at a collar Reynolds number of 277 and 0.24 m/s. Extended applicability rates it and lists the excursion with the extrapolation warning. |
| An unmet outlet tolerance on the last pass is reported | Every cabinet test through `assert_balanced` | `outlet_change` and `outlet_settled` report the coupled change apart from the airflow's `converged`; `outlet_settled` matches `outlet_change ≤ 0.002`, and the warning appears exactly when it is not met. |
| Study results keep each candidate's extrapolation list | `illustrative_cabinet_prescribed_film_wang_bounds` | `RatedMetrics` keeps `extrapolations`; the collar Reynolds excursion survives the conversion with the warning that refers to it. |
| A stalled split between segments says so | `analytical_balance_settles_at_a_step_of_the_friction_law`, `illustrative_pressure_balance_favors_the_segment_with_the_lower_loss` | `segment_balance` reports the spread reached, the criterion met (1 Pa + 10⁻⁸ of the drop, or 10⁻⁴ of it) and whether the fallback was used; a stalled split warns. The analytical step case stalls and reports its spread within 10⁻⁹ Pa of the pressures. |

**Mesh study of the R410A full microchannel condenser.** Illustrative coil with embedded properties: `thermocoil mesh examples/r410a-full-microchannel-condenser.thermocoil.json`.

| Cells per tube | 24 | 32 | 40 | 48 | 56 | 64 | 80 | 96 | 112 | 128 | 192 | 384 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Heat to air (W) | 761.869 | 761.790 | 761.718 | 761.769 | 761.892 | 761.987 | 762.115 | 762.202 | 762.263 | 762.309 | 762.413 | 762.517 |
| Pressure loss (Pa) | 13231.1 | 13235.7 | 13203.6 | 13210.9 | 13216.7 | 13198.6 | 13209.1 | 13201.4 | 13195.7 | 13191.4 | 13196.7 | 13190.7 |

From 40 cells the duty rises monotonically, by 0.10 W from 192 to 384 cells; below 40 the boundary cells dominate. Pressure loss is not monotone at any mesh shown. Use at least 96 cells per tube for this example and expect about 0.02% scatter in duty and 0.1% in pressure loss between neighbouring meshes. Richardson extrapolation does not apply to these sequences.

## Subcooling circuits after a liquid header

Illustrative and analytical checks; no measured coil with subcooling circuits has been compared. [Model](physics-models.md#subcooling-circuits-after-a-liquid-header)

| Test | Case | Criterion |
| --- | --- | --- |
| `illustrative_subcooling_hairpins_follow_the_liquid_header` | Illustrative R134a condenser, 3 rows × 8 tubes, four circuits against the air feeding two one-hairpin subcooling circuits at the bottom of the air outlet row, then of the air inlet row | Each stage carries the whole refrigerant flow within 10⁻¹²; branch results keep the layout's circuit numbers and flags; the subcooling circuits lower the liquid header's enthalpy; whole-coil energy residual and branch heat sum within 10⁻⁶; duty within 10 % of the same tubes as four plain circuits; the outlet row rates the stages once, the inlet row in turn |
| `analytical_subcooling_circuits_stay_in_an_outer_row` | One subcooling circuit at the top of row 1 | Moved to the middle row it is refused; it cannot join a Y-joint; reversing a plain circuit swaps its inlet and outlet tubes |
| `analytical_reversing_a_y_joined_circuit_mirrors_its_rows` | Two circuits joined after row 2 | Reversed, every pass moves to the mirrored row at the same position and direction, and the joint stays at the same pass |
| `analytical_last_hairpins_move_and_tidy_into_a_serpentine` | A circuit with one hairpin in each of rows 2 and 3, beside two one-hairpin circuits | Both last hairpins move in and their circuits are removed; tidied and reversed, the circuit enters at its lowest tube in row 3, rises along it and returns down row 2; moving path 2 of a Y-joint away leaves a valid plain circuit |
| `analytical_generated_circuits_keep_subcooling_circuits` | Design study of 1, 2 and 3 circuits from a baseline with two subcooling circuits | Every candidate has the same subcooling circuits, the others keep the baseline direction, and the layout is valid |

A lane that has no tube of a stage in some row carries its air across that row unchanged, in coupled (counterflow) layouts as in the others.

**STEP Y fitting and connecting tube after a middle row.** `analytical_y_joints_are_drawn_after_a_middle_row_and_at_the_outlet` checks that both branches end on the stem's outside circle and, after a middle row, that the connecting tube starts on it too, so no gap is left between the bodies. The code also checks that each branch reaches the stem and the connecting tube reaches the joined tube. Three illustrative three-row coils with many joined paths were exported, and FreeCAD 1.1 checked every solid: paths joined in pairs after row 2, the same with subcooling circuits in the air inlet row, and a hand-edited layout with one joint at the outlet. All solids were valid and closed, and no Y body overlaps a tube, a return bend or another joint's body by more than 0.01 mm³. The two branches of each fitting overlap each other by 6.64 mm³ where their bores merge. Every circuit of these coils has one hairpin per row; for more see [Y-joints clear of other parts](#y-joints-clear-of-other-parts).

## Y-joints between circuits

Two round-tube circuits can join at a Y-joint after a middle row or at the outlet. The checks are analytical or illustrative. **No measured Y-joint, flow split or coil data are compared.** [Model and limits](physics-models.md#hairpin-circuits-and-y-joints)

| Case | Kind | Check |
| --- | --- | --- |
| `analytical_y_joint_after_the_middle_row_keeps_each_circuit_until_the_joint` | Analytical | On the 3-row, 8-tube coil with four circuits entering in row 3, pairs joined after row 2 give two circuits. Each path crosses rows 3 and 2 in its own tubes, the joint is the connector ahead of the first joined pass, and the joined flow takes both row-1 hairpins. Joints after the inlet row or the last row, and circuits crossing the rows in opposite directions, are refused with the layout unchanged. A joint at the outlet keeps both circuits whole, and separating it gives back the two circuits exactly. |
| `analytical_y_joint_at_the_outlet_adds_its_loss_on_the_joined_flow` | Analytical | Two equal one-row paths of laminar constant-property water joined at the outlet take half the flow each within 10⁻⁶. With a zero Y-joint K the pressure loss equals that of the two separate circuits within 10⁻⁶; a K of 2 adds `2 G² / (2ρ)` on the joined flow within 10⁻⁶. |
| `illustrative_y_joined_r134a_condenser_balances_both_paths` | Illustrative | The illustrative R134a condenser at four times its flows, in four counterflow circuits joined in pairs after row 2 and then at the outlet. Branch flows sum to the supply within 10⁻¹², both paths reach each joint within 0.11 Pa, and energy closes within 10⁻⁶. Joined at the outlet, the duty is within 1% of the four separate circuits and the pressure loss is larger by the joint. |
| `analytical_generated_circuits_keep_y_joined_pairs` (study) | Analytical | A study of 2, 3 and 4 inlet paths on a baseline of pairs joined after row 2 generates one, one and two Y-joints after row 2 with an odd path on its own, all against the air. A baseline of joints that are not neighbouring pairs is refused. |
| `analytical_y_joints_are_drawn_after_a_middle_row_and_at_the_outlet` (core, STEP) | Analytical | Pairs joined after row 2 give two Y-joints of four valid closed solids and 18 return bends, and at the outlet two of three solids and 20 return bends. Both branches, and after a middle row the connecting tube, end on the stem's outside circle. Without return bends no joints are drawn. |
| Two-path cases of the circuit tests | Analytical, illustrative | The laminar two-path balance (`analytical_two_inlet_tee_balances_laminar_paths`) and the two-path R410A condenser balance with the Y-joint K defaulting to the U-joint K. A joint inside a hairpin or beyond the outlet is refused. |

**STEP import of Y-joints.** An illustrative three-row coil of Y-joined pairs plus one circuit was exported with the joints after row 2 and at the outlet. FreeCAD 1.1 (OpenCascade) reads every solid as valid and closed, and each passes the full boolean check on its own. The legs of a joint intersect no return bend: the common volume with each return bend near it is below 0.01 mm³. Every circuit of this coil has one hairpin per row; for others see [Y-joints clear of other parts](#y-joints-clear-of-other-parts).

```powershell
cargo test -p thermocoil-solver --test hairpin_circuits
cargo test -p thermocoil-solver --test segment_study y_joined
```

## Saved results and STEP geometry

A saved project keeps its rating and design study in a results file beside it, and the coil exports to STEP as one fin-pack block with whole tubes and return bends. The checks are analytical and geometric. **No measured data is involved.** [Results file and STEP contents](project-format.md#results-saved-beside-a-project)

| Case | Kind | Check |
| --- | --- | --- |
| `analytical_ratings_of_the_examples_read_back_unchanged` (solver) | Analytical | Each of the 42 documented examples with shipped tables is rated, written to JSON, read back and written again; both texts are identical. |
| `analytical_coolprop_ratings_of_the_examples_read_back_unchanged` (solver, opt-in) | Analytical | The same for the 15 examples on native CoolProp. |
| `analytical_rating_and_study_open_with_the_project` (io) | Analytical | A rating, a two-design study and its setup save beside `Hot water.json` as `Hot water.results.json` and read back unchanged. Saving without results removes the file. |
| `analytical_cabinet_airflow_field_opens_with_the_project` (io) | Analytical | The front-fan cabinet's 3D airflow field reads back with the same faces and the same sampled values. |
| `analytical_a_damaged_results_file_is_reported` (io), `analytical_a_stored_field_reads_back_and_a_damaged_one_is_refused` (airflow) | Analytical | A file of another format is reported by name. A field with a missing cell, falling faces or an infinite value is refused instead of drawn. |
| `analytical_flat_coil_is_one_fin_pack_with_whole_tubes_and_bends` (core) | Analytical | The 24-tube coil gives one fin pack with 24 bores, 24 tubes and 23 return bends. Every solid's boundary is closed, each edge bounds two faces in opposite directions, every vertex lies on its curves and surfaces, and the Euler–Poincaré genus equals the bore count. Without extension the tubes end in the fin pack's end planes. |
| `analytical_bent_coil_follows_its_bends_with_tori` (core) | Analytical | A U coil's tubes have eight half-tori in their two bends, and its far end faces back along −x, with the air inlet outside or inside. |
| `analytical_two_segments_and_flat_tubes_are_drawn` (core) | Analytical | Side-by-side, stacked and V pairs give two fin packs; a flat-tube core gives one bar per tube with fin layers between. |
| `illustrative_coil_writes_every_solid` (io) | Analytical | One solid entity and one colour per body, and every reference names an entity the file defines. |

**Independent import.** The command line exported eight documented projects, which FreeCAD 1.1.4 (OpenCascade) imported. Every solid is valid and closed with a positive volume, and each passes the full boolean check on its own. Checked together, the bodies are reported as touching: the tubes fill their bores exactly. The expected volumes are exact for the drawn shapes. A fin pack is `(H D − N π r_o²) L`. The tubes are `N π (r_o² − r_i²)(L + 2e)`. A bend is `π (r_o² − r_i²) · π R`, with `R` read from its torus. Bent cores keep the developed volumes because the bores are symmetric about mid-depth.

| Project | Bodies: packs / tubes / bends | Largest volume error | Export time |
| --- | --- | ---: | ---: |
| `dry-r134a-condenser` | 1 / 24 / 23 | 1.8 × 10⁻¹⁵ | 0.4 s |
| `dry-r410a-staggered-condenser` | 1 / 24 / 23 | 2.4 × 10⁻¹⁵ | < 0.1 s |
| `balanced-circuits` | 1 / 24 / 22 | 2.4 × 10⁻¹⁵ | < 0.1 s |
| `dry-r134a-condenser-headers` | 1 / 24 / 22 | 1.8 × 10⁻¹⁵ | < 0.1 s |
| `dry-r134a-condenser-v-pair` | 2 / 48 / 46 | 1.6 × 10⁻¹⁰ | < 0.1 s |
| `r410a-top-fan-cabinet`, bent | 1 / 72 / 68 | 2.3 × 10⁻¹² | 0.1 s |
| `dry-microchannel-multipass` | 13 fin layers / 12 bars | 0 (fills the face exactly) | < 0.1 s |
| `dry-louvered-microchannel` | 11 fin layers / 12 bars | 0 (fills the face exactly) | < 0.1 s |

```powershell
cargo test -p thermocoil-solver --test rating_round_trip -- --include-ignored
cargo test -p thermocoil-io --test project_results
cargo test -p thermocoil-core --lib solid
thermocoil step examples/dry-r134a-condenser-v-pair.thermocoil.json v-pair.step
```

## Design studies of two segments and sized headers

A study builds, prices, screens and rates both segments of a coil, and varies sized headers. The checks are analytical or illustrative. **No measured data is compared.** [Design studies](design-studies.md#two-coil-segments-and-sized-headers)

| Case | Kind | Check |
| --- | --- | --- |
| `analytical_two_copied_segments_build_and_cost_twice_one_coil` | Analytical | Two copies of the R134a condenser: metal mass, tube and return counts, core volume and cost are exactly twice one coil, and the per-coil charge is counted twice. The outer length stays that of one segment. A length limit is reported for segment 1 and segment 2 by name. |
| `illustrative_an_own_second_core_follows_the_core_variables` | Illustrative | A second segment at 70% of the length: a design at 0.9 of the length gives the first segment 0.9 and the second 0.63 of it. The second core takes the same fin pitch and three newly generated circuits, which validate. A fin variable that the second core lacks is refused with "second segment". |
| `analytical_header_diameters_vary_and_a_single_circuit_has_no_headers` | Analytical | A header variable without headers is refused. With one circuit both header diameters give the same heat and loss, bit for bit, and no headers. Narrow and wide inlet headers on four circuits give different losses. The 400 mm headers rate within 10⁻⁵ of ideal junctions. |
| `illustrative_segment_outlets_and_passes_reach_the_study_metrics` | Illustrative | The unequal segments leave with different subcooling, and the lowest segment subcooling is the smaller. A single coil reports its own outlet. The pass flow variation of the microchannel pair is the largest over the passes of both segments. |
| `analytical_two_segments_store_the_cells_of_both` (solver) | Analytical | The memory estimate of two copies is exactly twice one coil. |
| `analytical_headers_and_segments_offer_their_variables_results_and_prices` (ui) | Analytical | The form offers both header diameters, the lowest segment subcooling only with two segments, and asks for a price for the second core's own material. |

**Documented example.** [`dry-r134a-condenser`](../examples/dry-r134a-condenser.thermocoil.json) and its [V pair](../examples/dry-r134a-condenser-v-pair.thermocoil.json), which has twice the refrigerant and air, run through the same [factorial study](../examples/r134a-segment-study.json): tube length 0.9 and 1.1 m, fin pitch 2.1 and 2.54 mm, a 1.0 m length limit, illustrative prices of USD 11/kg copper, USD 3/kg aluminium, USD 6 per coil and USD 0.33 per return. The command line gives:

| Length, fin pitch | Status | Metal mass, kg | Core volume, L | Cost, USD | Heat, W | Loss, Pa | Subcooling, K |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 0.9 m, 2.1 mm, one coil | Feasible | 5.6836 | 12.070 | 65.550 | 3976.276 | 64174.59 | 3.6529 |
| 0.9 m, 2.1 mm, V pair | Feasible | 11.3672 | 24.140 | 131.099 | 7952.552 | 64174.59 | 3.6529 |
| 0.9 m, 2.54 mm, one coil | Feasible | 5.3999 | 12.070 | 64.654 | 3644.611 | 75102.55 | two-phase |
| 0.9 m, 2.54 mm, V pair | Feasible | 10.7998 | 24.140 | 129.307 | 7289.222 | 75102.55 | two-phase |
| 1.1 m, either pitch, V pair | Outside the length limit, for segment 1 and segment 2 | 13.2006–13.8907 | 29.505 | 152.01–154.18 | not rated | | |

Every mass, volume, cost and heat of the pair is twice that of one coil within 2 × 10⁻¹⁶, with the assembly charge counted twice. The pressure loss and subcooling are identical, and the lowest segment subcooling equals the outlet's. The two-phase outlet leaves the segment subcooling blank. The CSV ends with the two lowest-segment columns.

```powershell
cargo test -p thermocoil-solver --test segment_study
cargo test -p thermocoil-solver --lib two_segments_store
cargo test -p thermocoil-ui --lib study_form
thermocoil study examples/dry-r134a-condenser.thermocoil.json examples/r134a-segment-study.json --json single.json
thermocoil study examples/dry-r134a-condenser-v-pair.thermocoil.json examples/r134a-segment-study.json --json pair.json --csv pair.csv
```

## Sized round-tube headers and a pressure-balanced segment split

The header march, its effect on the circuit balance, and the pressure-balanced split between two segments are checked analytically and on illustrative cases. **No measured header pressure profile, circuit distribution or two-segment split is compared.** [Header model](physics-models.md#sized-round-tube-headers) · [Segment split](physics-models.md#two-coil-segments)

| Case | Kind | Check |
| --- | --- | --- |
| `network::headers::tests::analytical_dividing_header_recovers_the_dynamic_head_it_loses` | Analytical | Branches at one height see no header loss. Along three branches the dividing header's acceleration term is exactly `ρu²/2` at the last flow less that at the whole flow, within 10⁻⁹. Friction grows with distance. A combining header has the opposite acceleration and the same friction. Run losses take the larger head of each junction. |
| `network::headers::tests::analytical_lead_carries_the_whole_flow` | Analytical | Between the connection and the nearest branch the whole flow loses Churchill friction only. |
| `analytical_wide_headers_approach_ideal_junctions` | Analytical | Four water circuits with 400 mm headers match ideal junctions: heat within 10⁻⁶, circuit flows within 10⁻⁴ and pressure loss within 0.1%. |
| `analytical_lossy_inlet_header_starves_the_far_circuits` | Analytical | A 12 mm inlet header with run K 2 gives the circuit nearest its connection the most flow: the bottom circuit with a bottom connection, the top circuit with a top one. The coil loses more pressure than with ideal junctions. |
| `illustrative_condenser_headers_carry_vapor_in_and_liquid_out` | Illustrative | The R134a condenser in two circuits: the inlet header holds the inlet vapor density and the outlet header a liquid at least five times as dense. |
| `illustrative_two_phase_inlet_header_uses_the_mcadams_viscosity` | Illustrative | An R134a evaporator inlet at quality 0.65: the header viscosity lies between the phase viscosities, nearer the vapor's. The dividing inlet header recovers static pressure, the combining outlet header loses it, and the two equal circuits no longer split equally. |
| `analytical_headers_need_a_circuit_layout` | Analytical | Headers without a circuit layout, or of zero bore, are refused. Headers round-trip through JSON. |
| All header cases, `assert_consistent` | Analytical | The coil momentum residual is below 10⁻⁶ of the drop. The reported loss equals inlet less outlet pressure. Each single-inlet circuit's own loss runs from its inlet header pressure to its outlet, within 10⁻³ Pa. Each circuit reaches the outlet header pressure at its branch within 0.2 Pa. |
| `analytical_pressure_balance_keeps_identical_segments_equal` | Analytical | Two copies of the R134a condenser side by side: the balanced split stays exactly half and half, and heat and outlet pressure equal those of the equal split bit for bit. |
| `illustrative_pressure_balance_favors_the_segment_with_the_lower_loss` | Illustrative | Segment 2 has 70% of the length. At half the flow each, the shorter segment 2 loses more pressure, because it condenses less of its length. Balanced, segment 1 takes the larger flow, and the outlet pressures agree within 1 Pa. The flows add to the total within 10⁻¹². The mixed outlet weights each segment's enthalpy by its flow within 10⁻⁹, and refrigerant and air duties agree within 10⁻⁶. |
| `illustrative_facing_l_coils_and_stacked_slabs_rate_in_a_cabinet` | Illustrative | The stacked slabs in the top-fan cabinet, balanced: the outlet pressures agree within 1 Pa, the flows add to the total, the slabs carry different flows and energy closes within 10⁻⁶. |
| `illustrative_header_report_lists_each_circuit_at_its_headers` (io) | Illustrative | The HTML report describes both headers and lists every circuit's header pressures. The workbook restores the project. A balanced V pair names its common outlet. |

**Documented example.** The [header example](../examples/dry-r134a-condenser-headers.thermocoil.json) is the illustrative [R134a condenser](../examples/dry-r134a-condenser.thermocoil.json) in two hairpin circuits. The inlet header is 12 mm with run K 0.3, connected at the top. The outlet header is 8 mm with run K 0.3, connected at the bottom. `thermocoil rate` gives:

| Project | Heat, kW | Loss, kPa | Circuit 1, kg/s | Circuit 2, kg/s | Inlet header, kPa | Outlet header, kPa | Momentum residual, Pa |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Ideal junctions | 4.002 | 9.409 | 0.010000 | 0.010000 | — | — | 3.765 × 10⁻⁴ |
| Sized headers | 4.002 | 9.440 | 0.010043 | 0.009957 | −0.027678 | 0.058832 | 3.780 × 10⁻⁴ |

The inlet header recovers a little static pressure as it slows, so its flow-weighted loss is negative. The outlet header adds 0.059 kPa. Circuit 1, at the bottom beside the outlet connection, takes 0.43% more than half. The circuits' predictions of the outlet connection pressure agree within 0.031 Pa.

```powershell
cargo test -p thermocoil-solver --test circuit_headers
cargo test -p thermocoil-solver --lib headers
cargo test -p thermocoil-solver --test coil_segments
cargo test -p thermocoil-io --test engineering_reports
thermocoil rate examples/dry-r134a-condenser-headers.thermocoil.json
```

## Two coil segments

The equal refrigerant split, the air split and the outlet header are checked analytically and on illustrative cases. **No measured two-segment coil is compared.** [Model and limits](physics-models.md#two-coil-segments)

| Case | Kind | Check |
| --- | --- | --- |
| `segments::tests` (core, 4 tests) | Analytical | Placements round-trip through JSON, and unknown fields are refused. Each segment project carries half of the refrigerant mass flow within 10⁻¹². An own core changes only segment 2. Facing is refused on a flat coil and a G coil and accepted on L and U coils. A V is refused on a bent coil and below 10°. A water coil cannot have two segments. |
| `cabinet::tests::analytical_facing_pairs_cover_their_sides_and_meet_across_the_gap` (core) | Analytical | Facing L coils cover the left side, the back and the right side, and U coils also the front. On the shared walls, the leg ends are the entered gap apart, and the cabinet width is fixed by the legs and the gap. |
| `cabinet::tests::analytical_flat_pairs_stand_beside_or_above_the_first` (core) | Analytical | Side-by-side segments continue along the back wall after the gap. Stacked segments stand the face height plus the gap above the first, and the cabinet must hold both. |
| `analytical_identical_round_condenser_segments_double_one_half_coil` | Analytical | Two copies of the R134a condenser side by side, stacked or in a V give twice the heat and UA of one coil with half of both flows, within 10⁻¹². The outlet enthalpy and pressure are identical, and so are the pressure loss and the air outlet. The V angle does not change the heat. |
| `analytical_identical_evaporator_and_microchannel_segments_double_one_half_coil` | Analytical | The same doubling for the R134a evaporator, stacked, and the R32 microchannel condensing slab in a 50° V, whose segment 2 reports its own passes. |
| `analytical_unequal_segments_split_air_by_area_and_mix_at_the_lower_pressure` | Analytical | A second segment of 70% of the length takes air in proportion to face area, at one face velocity. With the equal split the outlets mix at the lower pressure at the mean enthalpy within 10⁻⁹. Refrigerant and air duties equal the sum of the segments within 10⁻⁶ and 10⁻⁹. The coil loss is the larger segment loss. |
| `analytical_two_segments_refuse_a_face_map_and_a_fan_without_a_cabinet` | Analytical | Both are refused with the reason. |
| `illustrative_facing_u_coils_share_a_symmetric_top_fan_cabinet` | Illustrative | Two facing U coils (⊂ ⊃), 50 mm apart, under a central top fan on the coarse grid. The face tiles hold both segments. Both take the same dry air and give the same heat within 10⁻⁶. The air of the segments adds to the coil's, and energy closes within 10⁻⁶ relative. |
| `illustrative_facing_l_coils_and_stacked_slabs_rate_in_a_cabinet` | Illustrative | Facing L coils (L ⅃) rate as two segments. Of two flat slabs stacked 20 mm apart under the top fan, the upper slab, nearer the fan, takes more air. A V in a cabinet whose depth does not fit it is refused. |
| `illustrative_two_segment_report_lists_both_segments` (io) | Illustrative | The HTML report names the V and lists both segments. The workbook restores the project. The segment CSV numbers half of its cells 1 and half 2. |

**Documented example.** The [V pair](../examples/dry-r134a-condenser-v-pair.thermocoil.json) is the illustrative [R134a condenser](../examples/dry-r134a-condenser.thermocoil.json) with twice its refrigerant and air, in a 60° V. `thermocoil rate` gives:

| Project | Heat, W | UA, W/K | Outlet, kPa abs | Outlet enthalpy, J/kg | Loss, Pa | Subcooling, K |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| One coil, 0.02 kg/s and 0.6 kg/s of dry air | 4032.642 | 313.046 | 946.1893 | 244811.84 | 73810.73 | 5.2131 |
| Two segments in a V, 0.04 kg/s and 1.2 kg/s | 8065.283 | 626.091 | 946.1893 | 244811.84 | 73810.73 | 5.2131 |

Heat and UA are twice those of one coil to the last digit, and the outlet state is the same. Each segment carries 0.02 kg/s and 0.6 kg/s of dry air at 2.268 m/s over 0.2235 m².

**Desktop.** The example opens from **Examples**, and the **Segments** view draws the 60° V with its caption. With **Own core**, segment 2 was shortened to 700 mm while segment 1 kept 1100 mm. **Results › Coil segments** then lists 0.733 and 0.467 kg/s of dry air, in the ratio of the lengths, and 0.0200 kg/s of refrigerant in each.

```powershell
cargo test -p thermocoil-solver --test coil_segments
cargo test -p thermocoil-core --lib segments
cargo test -p thermocoil-core --lib cabinet
cargo test -p thermocoil-io --test engineering_reports
thermocoil rate examples/dry-r134a-condenser-v-pair.thermocoil.json
```

## Genetic search and circuit length ratio

The genetic search follows NSGA-II, Deb, Pratap, Agarwal and Meyarivan (2002). These checks are analytical or illustrative, with no measured data.

| Case | Kind | Check |
| --- | --- | --- |
| `study::nsga::tests::analytical_constrained_domination` | Analytical | A design within its limits beats one outside them. Of two outside, the smaller shortfall wins. Otherwise Pareto dominance decides. |
| `study::nsga::tests::analytical_operators_stay_in_range_and_keep_the_mean` | Analytical | 20,000 crossovers and mutations stay within 0–1. Children centre on their parents within 0.01. A mutation moves 0.01–0.05 on average with distribution index 20. |
| `study::nsga::tests::analytical_genes_round_trip_through_levels` | Analytical | Ranges map linearly, lists by value order, and a gene decodes back to its level. |
| `circuit::tests::analytical_tapered_circuits_shorten_toward_the_top` | Analytical | A ratio of 1 gives the even bands. A ratio of 2 on 54 tubes and 18 circuits gives nine circuits of two hairpins per row below nine of one. Other ratios are valid layouts whose sizes change one way only. Ratios outside 0.1–10 are refused. |
| `circuit::tests::analytical_reversed_circuits_flow_against_the_air` | Analytical | Reversed circuits are valid, flow against the air and reverse back to the original. |
| `illustrative_genetic_search_improves_on_its_first_generation_and_resumes` | Illustrative | Four generations of eight designs of the dry hot-water coil, varying length, circuit count and circuit length ratio for the least cost and the most heat. A search stopped in the second generation, saved and continued equals an uninterrupted one. The last generation has at least as many designs within the limits as the first, and a later generation supplies a verified recommendation. Every design rebuilds with the circuits it was rated with. Invalid settings are refused. |
| `analytical_saved_studies_survive_the_form_unchanged` | Analytical | The desktop form keeps the population, generations and seed of a genetic search. |
| `illustrative_parallel_grid_recommends_only_full_solver_feasible_nondominated_candidates` | Illustrative | Designs start as soon as a worker is free. One worker and four give identical reports, including the order of designs and the confirmed recommendations. |
| `illustrative_seeded_latin_hypercube_round_trips_and_resumes_a_cancelled_batch` | Illustrative | A stopped study keeps its finished designs in order and continues to the same report as an uninterrupted run. |

```powershell
cargo test -p thermocoil-solver --lib nsga
cargo test -p thermocoil-core --lib circuit
cargo test -p thermocoil-solver --test design_study
```

## More than 16 parallel circuits

The round-tube network accepts 1–64 circuits. The flow balance has one unknown per supply stream and is the same at any count. These checks are analytical or illustrative, with no measured data. They are in `crates/thermocoil-solver/tests/parallel_refrigerant.rs` and use the illustrative R410A condenser at 2.45 MPa absolute.

| Case | Kind | Check |
| --- | --- | --- |
| `analytical_repeated_circuits_each_rate_as_the_single_coil` | Analytical | The coil, refrigerant flow and airflow are repeated 18, 27 and 64 times. The heat per circuit equals that of the single coil within 10⁻⁶ relative, and the pressure loss within 1 Pa. |
| `illustrative_many_unequal_circuits_balance` | Illustrative | 27 circuits with inlet loss coefficients from 0 to 4. The outlet pressures agree within 0.1 Pa, the flows sum to the supply, and a larger inlet loss gives a smaller flow. |
| `analytical_circuit_count_is_limited` | Analytical | 64 circuits are generated and valid. 65 are refused with the limit. |

```powershell
cargo test -p thermocoil-solver --test parallel_refrigerant
```

## Calculated cabinet airflow

The flow solver is compared with published and analytical flows. The complete cabinets are illustrative: **no measured face velocities of a unit are compared.**

**Flow solver**, `crates/thermocoil-airflow/src/checks.rs`:

| Case | Kind | Result |
| --- | --- | --- |
| Lid-driven cavity, Re 400 and 1000, 64 × 64 cells | Published, Ghia, Ghia and Shin (1982) | Within 0.02 of the lid speed at every tabulated point |
| Laminar channel | Analytical | Pressure gradient 6.115 against 6.0 |
| Turbulent channel | Published, Dean (1978) | Friction 0.545 against 0.577 |
| Channel that collects air through a resistance | Analytical, Taylor (1956) | Velocity over mean at 0.1, 0.5 and 0.9 of the height 0.770, 0.923 and 1.369 against 0.777, 0.935 and 1.344 |
| Sudden expansion | Analytical, Borda–Carnot without friction | Recovery 21.9 against 25 m²/s² |
| U coil, fan on top, closed front | Analytical | The three coil faces carry the fan flow within 0.2% |
| Plate of 2 mm or box of 100 mm on 0.2 m² of a 1 m² coil | Analytical | 0.8 m² stays open and carries the whole fan flow |
| U coil as high as the box, inner faces 0 and 25 mm inside the walls | Analytical | Same air cells, fan flow within 0.1% and face velocities within 0.02 m/s |
| Opening of 830 mm over a lower U coil with 800 mm to the front | Illustrative | Settles, and the coil carries the fan flow within 0.2% |
| Central drawing fan, 4,800 to 118,000 cells | Illustrative, hand estimate 42.56 Pa | 42.65 to 42.59 Pa |
| U coil 1.2 m high, fan on top, 4,900 to 70,000 cells | Illustrative grid study | 4.190 to 4.200 m³/s |
| Steps of a V slab 0.8 m long at 30° from upright, 40 and 25 mm cells | Analytical | Before stretching, the steps hold 91% of the slab area in 40 mm cells and more than 94% in 25 mm cells, short by about half a cell at each end; stretched, they hold it within 10⁻⁹ |
| Symmetric V of two such slabs under a central fan on top, drawing and blowing | Analytical | Each slab carries 0.5000 of 1.0 m³/s; together within 0.2% and equal within 2% |
| Velocity and static pressure kept in every cell, central drawing fan | Analytical | A section across the box carries the 1.8 m³/s fan flow within 1%; the mean static pressure in front of the coil is −(R + ½ρv²) within 3% |
| Field sampling and sections | Analytical | A linear field is reproduced exactly between cell centres; solids are left out |
| Streamlines of a uniform flow and of a solid rotation | Analytical | Straight lines at the set spacing; circles that close with radius drift below 0.2% |

**Complete ratings.** The bundled [front-fan](../examples/r410a-front-fan-cabinet.thermocoil.json) and [top-fan](../examples/r410a-top-fan-cabinet.thermocoil.json) condensers, and the [V-pair](../examples/dry-r134a-condenser-v-pair.thermocoil.json) condenser in a cabinet built for it in `tests/cabinet.rs`: inside the V, 0.2 m of space above it, three 200 mm fans on top and an illustrative entered coil drop of 40 Pa at 2.2 m/s, as its prescribed air film has no friction correlation. Each is compared with the same coil and airflow spread evenly:

| Example | Grid | Airflow, m³/s | Face velocity, m/s (least to greatest) | Variation | Coil loss, Pa | Heat, W | Heat with even air, W |
| --- | --- | ---: | --- | ---: | ---: | ---: | ---: |
| Flat coil, fan in front | Coarse | 0.8682 | 1.436 (1.276–1.638) | 6.8% | 15.07 | 8255.7 | 8262.0 |
| | Normal | 0.8689 | 1.437 (1.276–1.637) | 6.7% | 15.08 | 8258.7 | 8264.9 |
| | Fine | 0.8696 | 1.439 (1.276–1.638) | 6.7% | 15.10 | 8262.2 | 8268.3 |
| U coil, fan on top | Coarse | 2.0707 | 1.161 (0.652–2.432) | 35.6% | 13.78 | 18731.9 | 19528.5 |
| | Normal | 2.0712 | 1.162 (0.631–2.493) | 36.1% | 13.85 | 18721.7 | 19529.5 |
| | Fine | 2.0712 | 1.162 (0.616–2.521) | 36.3% | 13.83 | 18717.1 | 19529.5 |
| V pair, three fans on top | Coarse | 1.0139 | 2.268 (1.742–2.894) | 15.4% | 44.09 | 8054.2 | 8065.3 |
| | Normal | 1.0139 | 2.268 (1.769–2.854) | 13.9% | 43.70 | 8056.7 | 8065.3 |
| | Fine | 1.0139 | 2.268 (1.801–2.822) | 13.3% | 43.54 | 8057.9 | 8065.3 |

In these cases uneven air costs 0.1% of the heat with the front fan, 4.1% with the top fan and 0.1% in the V. The grids agree within 0.2% on airflow and 0.1% on heat. In the V the air speeds up along each slab toward the fans, from 1.77 m/s at the apex to 2.83 m/s at the upper edge on the normal grid; both slabs carry the same air. The variation of the V still falls from 15.4% to 13.3% between the grids. The V airflow is entered, so its volume is the same on every grid.

Every example settles in one pass, because the first airflow starts from the outlet air of the coil rated with even air. [Run times](benchmarks.md)

`crates/thermocoil-solver/tests/cabinet.rs` checks on illustrative cases that:
- fan pressure balances the coil, cabinet and outlet losses, and the face map carries the air of the fans;
- a symmetric cabinet gives a symmetric face, and two equal fans share the flow within 0.2%;
- a box against the coil shades the part it covers, and eddies behind it do not keep the solution from settling;
- an entered drop of 30 Pa returns within 2%;
- blowing fans, a G coil, a flat-tube G coil with a fan curve and a wet water coil run;
- space around the coil leaves the heat unchanged within 0.2% when there is no air above the coil, and takes a fan wider than the space between coil and front;
- a deeper cabinet makes the air from a top fan more even;
- a symmetric V under centred fans feeds both slabs within 2%, the air rises faster near the fans, fans moved toward the back draw more through the back slab, and a V with fans in front is refused;
- blocked cabinets, fans outside their curve and missing coil losses are refused with the reason, and cancelling stops the solution.

`crates/thermocoil-io/tests/engineering_reports.rs` checks the face velocity drawing in the HTML report and the cabinet in the workbook snapshot.

**Flat tubes with uneven air.** The Kim–Mudawar friction steps where a phase turns turbulent, so an exact pressure balance between tubes with different airflows may not exist. The balance then settles at the step and says so. The illustrative 32-tube G coil gives 6191.14, 6191.14 and 6191.12 W at 24, 48 and 96 cells per tube. `network/balance.rs` has an analytical check of a stepped friction law.

**A rounding residue of quality.** A condensing zone can end at a quality of about 10⁻¹¹ instead of zero. A saturated condenser state within 10⁻⁹ of the liquid line counts as liquid, so the next cell does not open another condensing zone for the residue.

**Phase boundaries in return bends.** A bend adds no heat, and its loss equation is continuous across the saturation lines. The condenser continues in the zone that the pressure after the bend gives.

## Inner-grooved tubes

**Correlations against published measurements.** The unit tests in `correlation/grooved.rs` hold samples of these data. The larger comparisons were made once and are not automated.

| Quantity | Data | Mean absolute deviation |
|---|---|---:|
| Bore dimensions | NISTIR 6333 tube: flow area, perimeter, hydraulic diameter | within 2 % |
| Condensation film | 677 readings of NISTIR 6095: R410A / R125 / R32 / R134a | 8.8 / 10.7 / 11.4 / 14.7 % |
| Boiling film | Reported by the authors: single-component fluids / zeotropic mixtures | 10.3 / 12.3 % |
| Two-phase friction | NISTIR 6333: 205 condensing and 626 evaporating NIST tests | 10.3 / 11.0 % |
| Two-phase friction | NISTIR 6333: other laboratories, 5/16 to 5/8 in tubes | 13–22 % |
| Single-phase film | Seven water-tested tubes of Wang, Chiou and Lu | 0.79–1.03 of measured |
| Single-phase friction | The same seven tubes | 1–6 % on 7 mm, 25–30 % low on 9.52 mm |

One group of NISTIR 6333, the 1/2 in condensing tests of Iowa State University, deviates by 74 %. Its very small losses nearly cancel against deceleration. One near-dry R134a condensing reading is overpredicted by 42 %. The single-phase friction authors' equation had a 4.7 % mean error in the independent tests of Meyer and Olivier.

The Cavallini et al. (2009) condensation model was also compared with the NISTIR 6095 readings. It was about 18 % high, with a 22 % mean deviation, so it was not used. At a 6.5 mm root diameter, a usual 7 mm tube, the two models agree mostly within 25 %. At 4.6 mm the model used here is up to 35 % higher. No measured 7 mm condensation data were available to this project, so treat condensation in small grooved tubes as an estimate.

**Complete coils.** These coils are illustrative and have no measured data. Each grooved coil is compared with a plain bore of the same root diameter.

| Example | Heat, grooved / plain | Tube pressure loss, grooved / plain | UA, grooved / plain |
|---|---:|---:|---:|
| `grooved-r410a-condenser` | 3956 / 3898 W | 22.1 / 17.4 kPa | 465 / 427 W/K |
| `grooved-chilled-water` | 2961 / 2933 W | 90.3 / 71.0 kPa | 408 / 398 W/K |

`grooved-r410a-wet-evaporator` gives 1586.2 W, 49.2 kPa and 17.4 K of outlet superheat. The gain in coil heat is small where the air side governs. A long circuit at high mass flux can lose capacity with grooves, because the higher pressure drop lowers the condensing temperature.

`tests/grooved_tubes.rs` checks energy and momentum balances, zone order, the film gain over a plain tube, mesh refinement, parallel circuits with three refrigerants, rejection of plain-tube models, and dry and wet evaporators with all three refrigerants through native CoolProp.

```powershell
cargo test -p thermocoil-core grooved
cargo test -p thermocoil-solver --test grooved_tubes
thermocoil rate examples/grooved-r410a-condenser.thermocoil.json --duty fin-tube-condenser
```

## Coupled ratings

These are numerical checks on illustrative coils. They contain no measured data. Four measures shorten cross-counterflow ratings:

- Saturation properties from native CoolProp are interpolated by Chebyshev polynomials in the logarithm of pressure, from 100 kPa absolute to 92 % of the critical pressure. A native test compares them with direct solves: within 6 × 10⁻¹¹ of the latent heat in enthalpy, 2 × 10⁻¹⁰ in density and 2 × 10⁻⁸ in transport properties. CoolProp itself has no R32 conductivity below about 185 kPa absolute.
- Air-row sweeps use Anderson mixing. [Interfaces](governing-equations.md#cross-counterflow-air-interfaces)
- Each cell starts from its result in the last sweep and takes secant steps.
- The wet-fin temperature field starts from the previous air state.

## Fan curves and condenser temperature checks

These are numerical checks on illustrative coils. They contain no measured data.

**Condenser cells near the air temperature.** A single-phase condenser cell is refused when its heat would carry the refrigerant past the inlet air temperature. The pressure drop also changes the temperature, so the outlet enthalpy is judged at the inlet pressure. Trials that only bracket a phase boundary are not checked. Two valid cases need this:

- Liquid brought to the air temperature still loses pressure, which cools it slightly further. A one-row R410A coil, 18 m long with air at 22 °C, ends 1.1 × 10⁻⁴ K below the air.
- The first trial of a cell may impose a dew point that pressure drop alone has already passed. It only brackets the boundary. R32 and R410A vapor entering at 2.95 MPa absolute and 0.0003 K of superheat rate within 0.05 W of the same coils at 0.001 K.

**Fan search.** The search finds the airflow at which the fan carries the coil and the external losses. It needs three or four ratings of the coil.

| Example | Airflow (m³/s) | Duty to air (kW) | Coil ratings |
|---|---:|---:|---:|
| Dry water coil | 0.164461 | 4.489 | 4 |
| Fully wet chilled-water coil | 0.195576 | −4.920 | 3 |
| R32 condenser | 0.509677 | 5.785 | 3 |
| R410A herringbone condenser | 0.508050 | 4.117 | 3 |

The fully wet example finds this point without a search window.

**Static pressure, speeds and shaft power.** Analytical tests check that a project with a single curve keeps its meaning, that selecting a speed loses no curve, that a static curve balances the same losses, and that shaft power scales with density. Flow in the wrong unit is rejected when the air power would exceed the shaft power.

## Design-study form and desktop files

All checks are analytical or illustrative; no measured data is involved. [Variables and workflow](design-studies.md)

| Check | Kind | Result |
| --- | --- | --- |
| `illustrative_rows_and_circuits_rebuild_the_bank_of_a_slit_fin_coil` | Illustrative | Eight designs vary rows, slit height and air volume flow of a slit-fin water coil. All rate, the fin pack keeps its margins around the smaller bank, and circuits are regenerated. |
| `study_form` tests | Analytical | Saved study definitions pass through the form unchanged, the first study of a round and a microchannel project is ready to run, typed entries become distinct levels or a message, a cost estimate asks for every material price, shown units convert exactly and suggested file names are valid. |

**On screen, Windows 11.** The application opened and saved projects and study files through the Windows dialogs, asked before discarding unsaved changes and on closing the window, ran, sorted, saved, reopened, stopped and continued design studies, and showed the pages in light and dark and at the 1000 × 665 minimum window. These are visual checks, not automated tests.

## Louvered and slit fins from their dimensions

The slit estimate for 5 mm tubes is compared with measured coils below. [Slit fins on tubes of about 7 mm and larger](#slit-fins-on-tubes-of-about-7-mm-and-larger) have a correlation of their own. The other checks are analytical or illustrative, and no measured louvered coil was compared. [Equations, limits and sources](physics-models.md#louvered-and-slit-round-tube-fins)

**Measured slit coils.** Nasuta (2017) measured eight coils with 5.2 mm tubes, one or two rows and 5 slits per row. The check uses the mean of the three water flows at each of three airflows per coil:

| Quantity | Coils | Mean error | Mean absolute error | Largest error |
|---|---|---:|---:|---:|
| Air film | Four production coils | −2.0% | 6.5% | 26.9% |
| Air film | Four prototype coils, probable poor fin contact | +29.7% | 29.7% | 39.3% |
| Air pressure drop | All eight | −6.7% | 8.1% | 19.4% |

This is not an independent validation. The film factor of 1.5 was set from the production coils, and the friction factor of 0.834 was fitted by the thesis author to the same eight coils. The test is `measured_slit_coils_bound_the_film_estimate_and_friction`.

| Case | Type | Result |
|---|---|---|
| Louvered j and f, 2, 3 and 6 rows, Re 500–4000 | Analytical | Both j equations, the blend and f match an independent logarithmic restatement within 1e−9 |
| One-row plain j and f, Chang and Wang j | Analytical | Match independent restatements within 1e−9 |
| Louver j equations at Re 1000 | Analytical | Differ by less than 15% on two rows and by more on three and six |
| Selection | Illustrative | Louvers outside the data are extrapolated with a note or refused in published mode. One-row louvers store a film only. Slits are rated in extended mode and refused outside the data in published mode |
| Flat-tube louvers, 1.5 mm pitch | Illustrative | Chang and Wang is selected and is within 15% of the Kim and Bullard film at 1.7 mm |

The bundled [dry plain-fin water coil](../examples/dry-predicted-airside.thermocoil.json) was rated with each profile at collar Re 2621, using illustrative 1.1 mm high louvers at 2.4 mm pitch, or 5 slits per row, 2 mm wide and 1.1 mm high. Its 9.97 mm tubes are inside the data of the louver correlation and of Wang, Lee and Sheu's slit correlation:

| Fins | Rows | Heat to air (W) | Air film (W/(m²·K)) | Surface efficiency | Air pressure loss (Pa) |
|---|---:|---:|---:|---:|---:|
| Plain | 4 | 4424.25 | 62.57 | 0.843 | 52.45 |
| Louvered | 4 | 4873.40 | 122.40 | 0.741 | 96.94 |
| Slit | 4 | 4744.39 | 93.42 | 0.786 | 53.98 |
| Plain | 1 | 2136.95 | 66.71 | 0.825 | 12.53 |
| Louvered | 1 | 2825.39 | 114.49 | 0.741 | Not predicted |
| Slit | 1 | 2689.70 | 102.97 | 0.759 | 15.46 |

Energy residuals stay below 10⁻¹⁰ W.

## Hairpin circuits

Round-tube circuit layouts are built from same-row hairpins, with separate hairpin bend and U-joint coefficients, and two paths may join at a Y-joint. [Method and limits](physics-models.md#hairpin-circuits-and-y-joints)

All cases are analytical or illustrative; no measured hairpin or tee data are compared. `crates/thermocoil-solver/tests/hairpin_circuits.rs` , `circuit_rating.rs` and `circuit_flow.rs`:

| Case | Kind | Check |
| --- | --- | --- |
| `analytical_two_inlet_tee_balances_laminar_paths` | Analytical | Constant-property laminar water in one row of 12 tubes. Circuit 1 has inlets of one and two hairpins and one hairpin after the tee; circuit 2 has two hairpins. Hagen–Poiseuille losses give inlet flows of 4/11 and 2/11 of the supply and 5/11 for circuit 2. The solver matches them within `5 × 10⁻⁷ kg/s`, the tee arrival pressures within 0.011 Pa, and the inlet 1 and outlet pressure losses within 0.01 Pa. |
| `analytical_hairpin_bends_and_u_joints_use_their_own_coefficients` | Analytical | Four tubes in a row: two hairpin bends at K = 0.8 and one U-joint at K = 2.5 give `(2 × 0.8 + 2.5) G²/(2ρ)` within 10⁻⁶ relative, on the serial path and on a one-circuit layout. Without a U-joint value the U-joint takes the hairpin K. |
| `illustrative_two_inlet_r410a_condenser_balances_its_tee` | Illustrative | The illustrative staggered R410A condenser at twice its supply flow, in two circuits, with circuit 1's two air-inlet-row hairpins as separate inlets. Tee arrival pressures and circuit outlets agree within 0.11 Pa, the inlet flows sum to the circuit flow within 10⁻¹² relative, the mixed enthalpy lies between the inlets', and relative energy closure is below 10⁻⁶. The duty is within 5 % of the single-inlet layout. Fabrication counts 12 hairpin bends, 8 U-joints and 1 tee. |
| `illustrative_layouts_that_are_not_hairpin_circuits_are_named_and_rejected` | Illustrative | A far-end inlet, a far-end bend to a tube that is not the hairpin partner, a tee inside a hairpin, a tee after the last pass, an odd tube count and return bends across rows are each rejected with the circuit named. |
| `illustrative_hairpin_edits_keep_the_layout_valid` | Illustrative | Swapping a hairpin's inlet leg, moving a hairpin along its path or to another circuit, and splitting and rejoining inlets keep a valid layout. An inlet keeps its last hairpin. |
| `circuit_rating::analytical_two_row_cross_counterflow_matches_the_coupled_cell_equations` | Analytical | A two-row, two-tube hairpin entered at the air-leaving row. Four linear cell equations, coupled through both air lanes, give each cell duty within 10⁻⁶ W. |
| `circuit_rating::analytical_parallel_laminar_paths_match_hagen_poiseuille` | Analytical | Circuits of one, two and three hairpins carry 6/11, 3/11 and 2/11 of the supply. |

Generated layouts split each row's hairpins into bands, one per circuit. Eight tubes per row in three circuits gives one, one and two hairpins per row. Return bends across rows are refused with a message such as `circuit 1: row 2, tube 3 must continue through its hairpin to tube 4 of the same row`. The [Taylor Coil C reconstruction](#dry-cross-counterflow-circuitry-and-taylor-coil-c) therefore uses same-row hairpins.

In the native tests each hairpin has its own circuit. In `parallel_refrigerant.rs`, the serial full-path evaporator is folded into one hairpin of the same total tube length, and two such hairpins side by side must each reproduce it within 10⁻⁴. The small-bore 4249 kg/(m²·s) case uses one circuit per hairpin. In `face_map.rs`, the skewed-face R410A evaporator uses two hairpins of 2 m legs.

## Process exit after native CoolProp ratings

A thread that both raised CoolProp C++ errors and called `HAPropsSI` can fault in CoolProp's `thread_local` destructor when it exits. The Windows loader swallows the fault, but it can leave a lock of the MinGW thread library held, and the process then never exits. The solver starts fresh threads for each batch of circuit groups, so this matters for every native rating with humid air.

`thermocoil-properties` therefore runs every exclusive CoolProp call on one thread that lives as long as the process. That covers `PropsSI`, `HAPropsSI`, `PhaseSI`, the global strings and the `AbstractState` factory. The parallel `AbstractState` updates and reads run on the worker threads.

Both cases are reproduction checks; no measured data are involved.

| Case | Kind | Check |
| --- | --- | --- |
| Thread-churn probe, CoolProp called on the worker threads | Reproduction | 40 batches of 16 threads, each making 200 R410A P–h flashes (every fifth out of range, so CoolProp throws) and 10 `HAPropsSI` states, then exiting. 2–6 access violations on exiting threads per run; the process hung at exit in 3 of 3 runs. With only the P–T flash, only the P–h flash, only humid air, P–T with humid air, or P–T with P–h: no access violation in 320–640 thread exits each, and a clean exit. |
| The same probe with the CoolProp thread | Reproduction | 0 access violations in 1920 thread exits, and a clean exit in 3 of 3 runs. |
| `coolprop::tests::analytical_native_worker_threads_leave_process_exit_unblocked` (native) | Reproduction | The test runs 24 batches of 16 such threads in a child process and requires the child to exit within 180 s. It passes in about 5 s. With the CoolProp thread bypassed, the child hung and the test failed. |

## Partly wet face lanes

The partly wet Pirompugd, Wang and Wongwises (2007) correlation rates each face lane of a face-mapped or bend-weighted bank as a four-row bank at its own inlet state, face mass flux and wet area. [Method and limits](physics-models.md#predicted-partly-wet-plain-fin-transfer)

All cases are illustrative or analytical; no measured nonuniform-air data are compared. `crates/thermocoil-solver/tests/partly_wet_face_map.rs` and `bent_coil.rs`, on the illustrative partly wet chilled-water coil (six tubes per row, four rows, 4 cells per leg, 24 face lanes, 27 °C and 50 % RH air at 101.325 kPa absolute):

| Case | Kind | Check |
| --- | --- | --- |
| `analytical_uniform_face_lanes_follow_the_wet_area_exponent` | Analytical | With one uniform tile, lanes share Re and Pr, so each lane's sensible film equals a reference lane's times `(A_wet / A_wet,ref)^(0.03322·4 − 0.3148)` within 10⁻⁵. Lane wet areas differ (the coolant warms along its path) and converge within 10⁻⁶. Dry air, moisture and energy close. |
| `illustrative_skewed_face_wets_and_films_each_lane_by_its_own_flow` | Illustrative | 2 × 4 tiles with relative mass flux 0.8 to 1.2 from bottom to top: the top tubes have the higher films, every lane reports its wet area, and the duty stays within 5 % of the uniform face. |
| `illustrative_lane_outside_the_test_air_range_is_named` | Illustrative | A tile at 26 °C, outside the 26.5–27.5 °C test range, stops the rating and names the lane. |
| `bent_coil::illustrative_bends_are_checked_against_the_coil_and_the_air_models` | Illustrative | An L coil with a 0.7 bend air flow factor rates lane by lane, and the reported project keeps no face map. |

Release build:

| Air | Duty to air | Bank wet area | Lane wet areas | Lane sensible films | Ratings | Largest lane residual |
| --- | --- | --- | --- | --- | --- | --- |
| Uniform, bank-average model | −2750.037 W | 0.91099 | — | 56.48 W/(m²·K) | 6 | 1.1e−8 |
| Uniform, 24 face lanes | −2749.923 W | 0.91088 | 0.796–0.975 | 55.78–57.88 W/(m²·K) | 6 | 1.8e−7 |
| Skewed 0.8–1.2, 24 face lanes | −2739.272 W | 0.89151 | 0.780–0.965 | 52.44–61.06 W/(m²·K) | 5 | 4.0e−7 |

The relative energy residual is 9.4e−12 in each. Resolving the lanes changes the uniform-face duty by 0.004 %.

## Header flow and condensing temperature

The refrigerant mass flow is the supply header total. The circuit network splits it until every circuit reaches the outlet header at the same absolute pressure. A condenser rating reports the dew temperature at the inlet and outlet pressures and notes a pressure drop that uses most of the inlet temperature difference to the air. [Method](physics-models.md#parallel-refrigerant-evaporator-and-wet-coil-circuits)

All cases are illustrative or analytical; no measured data are compared. `crates/thermocoil-solver/tests/circuit_flow.rs`, illustrative R410A condenser (embedded table, 2.45 MPa absolute inlet, 40.53 °C dew temperature):

| Case | Kind | Check |
| --- | --- | --- |
| `analytical_header_flow_is_split_among_uneven_circuits` | Analytical | Eight tubes per row in three circuits (6, 9 and 9 passes). The branch flows sum to the supply within 1e−12 relative; the short circuit carries more than a third and the long ones less. |
| `illustrative_condensing_temperatures_follow_the_rated_pressures` | Illustrative | One circuit, 22 °C air: the reported share equals (inlet − outlet dew) / (inlet dew − air) to 1e−12, is below 0.05 and raises no note. |
| `illustrative_pressure_drop_that_takes_most_of_the_difference_is_noted` | Illustrative | One circuit at three times the flow, 30 °C air: the drop takes about 0.67 of the 10.5 K difference and is noted. Two circuits at the same total take under 0.2, are not noted and transfer more heat. |
| `illustrative_dew_temperature_below_the_air_is_noted` | Illustrative | One circuit at three times the flow, 36 °C air, 48 cells per leg: the outlet dew temperature is below the air (share 1.23) and the collapse note is given. |

## Native humid air along the inlet line

CoolProp's `HAPropsSI` runs under one process lock. A rating with native humid air therefore samples the inlet line of constant pressure and humidity ratio at 0.125 K nodes and interpolates between exact native states. [Method](physics-models.md#properties)

| Case | Kind | Check |
| --- | --- | --- |
| `air_line::analytical_line_reproduces_a_curved_provider` | Analytical | A provider with quadratic enthalpy, linear volume and exponential relative humidity is reproduced to 1e−9 K, 1e−12 relative in `c_p` and volume and 1e−8 in relative humidity. Off-line states go to the provider. |
| `air_line::analytical_native_line_matches_coolprop_humid_air` (native) | Analytical | 160 states from 300 to 369 K at 35 °C, 45 % RH inlet humidity ratio, 101.325 kPa absolute. Worst errors against `HAPropsSI`: 3.2e−12 K, `c_p` 1.7e−10, volume 7.0e−12 and relative humidity 1.4e−10 relative. The dew point is identical. |

The rating resolves an entered volume flow with the project's own air provider. A rating stays current when only that derived mass flow differs from the stored one. `studio::tests::analytical_resolved_air_mass_keeps_a_volume_flow_rating_current` checks it.

## Bent coils

Bent (L, U, G and wraparound) coils give each tube row its developed length through the bends and can scale the air through a bend. [Physics and limits](physics-models.md#bent-coils)

All cases are illustrative or analytical. No measured data for bent coils exist in the project.

`crates/thermocoil-core/src/shape.rs` and `crates/thermocoil-solver/tests/bent_coil.rs`:

| Case | Kind | Check |
| --- | --- | --- |
| G coil, 3 rows at 22 mm pitch | Analytical | Inlet row longer by `θ e` = 3π/2 × 22 mm, middle row unchanged, outer and inner rows symmetric, 270° turned. |
| Air weight over a bend window | Analytical | The bend arc carries its factor; a window half in the bend carries the mean. |
| Plan positions of the L, U and G presets | Analytical | The mid-depth line's far end, first straight and first bend midpoint match the closed-form straights and 90° arcs within 1e−12 m and rad. The plan sketch, the isometric view and the 3D view all draw from it. |
| Overall plan size | Analytical | Flat, U and single 180° bend bounds match the outer-face radii within 1e−12 m, including an extreme inside an arc. |
| 3D path, `thermocoil-ui::sweep` | Analytical | L, U and G points at three depths match the plan positions within 2e−6 of the overall size and turn the same way seen from above. A flat coil keeps its coordinates. |
| 3D picking on a U coil | Analytical | Rays from above hit the tube at 59 positions around the coil, miss beyond the axial section, and miss the open middle. |
| HTML report plan of a U coil, air outside and inside | Analytical | Arc radii of the mid-depth line, tube rows and both faces match the geometry within 1e−5 m at one scale. Straight lengths, bend labels and overall size match. A flat coil has no plan. |
| 3D scene without an operating point | Analytical | Draws with zero flow and film; invalid bends or dimensions are rejected. |
| Single centered row, G shape | Analytical | The row lies on the mid-depth line: duty equals the flat coil to 1e−12. |
| 3-row water coil, L shape, air outside and inside | Analytical | Rated length per row equals `tubes × (L + θ e)` to 1e−12, total equals the flat coil. Energy residual below 1e−8. Duty within 2 % of flat. |
| Two parallel R410A circuits, U shape | Illustrative | Same row-length checks on the parallel path; duty within 2 % of flat. |
| Bend air flow factor 0.4 on three whole cells | Analytical | Bend lanes carry 0.4 of a straight lane, straight lanes `16 / (16 − 0.6 n)` of the mean, total air to 1e−12. Duty falls. The rating keeps the user's inputs, without a face map. |
| Louvered flat-tube slab, factor 0.5 | Illustrative | Tube length unchanged to 1e−12; the first bend cell of an interior tube carries half a straight cell's air; duty falls. |
| Bend past the finned length; factor with fan/system or partly wet model | Analytical | Rejected. A factor of 1 with a fan system validates. |

Row-length effect alone, 0.03 m inner-face radius, 90° bends, uniform air, and the U coil with less air through its bends:

| Coil | L | U | G | U, factor 0.7 | U, factor 0.4 |
| --- | --- | --- | --- | --- | --- |
| 3-row water coil, air outside | −0.023 % | −0.047 % | −0.073 % | −0.53 % | −2.94 % |
| 3-row water coil, air inside | −0.020 % | −0.041 % | −0.064 % | −0.52 % | −2.93 % |
| 2-circuit R410A condenser, air outside | −0.057 % | −0.105 % | −0.158 % | −0.16 % | −0.48 % |
| 2-circuit R410A condenser, air inside | +0.012 % | +0.014 % | +0.019 % | −0.07 % | −0.44 % |

The developed row lengths change the duty by less than 0.2 %. Air the bends do not pass changes it far more, so a measured bend airflow matters more than the bend geometry.

The plan sketch, the isometric view, the 3D view and the HTML report were also inspected by eye for a flat coil, the L, U and G presets, a G coil with air entering inside, an edited three-bend coil with unequal faces, U- and L-shaped flat-tube slabs, and a bend past the finned length, which shows a message instead of a core. These are visual checks, not automated tests.

## Face maps with per-lane calculated air films

Inlet air face maps work on staggered banks, with every round-tube rating model, on the serial path and parallel circuits, and on flat-tube cores. A calculated air film is evaluated again in each face lane at that lane's inlet state and face mass flux: Wang, Chi and Chang (2000) dry plain fins, the Wang et al. herringbone and Wang, Hsieh and Lin (1997) fully wet regressions, the Stephan (1959) plain-fin channel, and Kim and Bullard (2002) louvers. A lane equals one tube position over one axial cell. A flat-tube lane is the tube's share of its neighbouring air gaps. [Physics and limits](physics-models.md#nonuniform-inlet-air-face-maps)

All cases below are illustrative or analytical. No measured data for maldistributed coils exist in the project, so none of them validates the lane films against experiment.

`crates/thermocoil-solver/tests/face_map.rs`:

| Case | Kind | Check |
| --- | --- | --- |
| Uniform 2 × 3 map on the 4-row staggered Wang dry water coil | Analytical | Every lane film equals the uniform-air bank film to 1e−12. Duty agrees with the uniform-air rating to 1e−6 and air pressure change to 1e−3 relative. |
| Skewed map, relative flux 0.6–1.4, ±1.5 K, same coil | Illustrative | Lane film rises strictly with lane flux. Reported film and air pressure change equal the flow-weighted lane means to 1e−12. Each segment carries its lane's film. Air mass residual below 1e−13 kg/s. |
| Two parallel R410A circuits, staggered Wang dry, flux 0.8–1.2 | Illustrative | Outlet spread below 0.11 Pa and energy residual below 0.1 %. The circuit in the faster air rejects more heat. At flux 0.6–1.4, circuit 1 gets less than 0.9 of circuit 2's flow, too little for Shah's Regime I at its dew point. It is rated with the slow-vapor regimes and a note, and the outlet spread stays below 0.11 Pa. |
| Fully wet Wang chilled-water coil, flux 0.85–1.15 | Illustrative | Lane films follow flux. Condensate positive and moisture residual below 1e−10 kg/s. Pressure change predicted. A 0.6–1.4 skew drives the slowest lanes to saturation, outside the single-vapor air model. |
| Wet chilled-water coil with the Wang dry film as sensible film | Illustrative | Lane films follow flux, condensate forms, and no lane or bank air pressure change is reported. |
| Uniform 3 × 2 map on the louvered liquid microchannel | Analytical | Every strip film equals the bank louver film. Duty agrees to 1e−9 and air pressure change to 1e−6 relative. |
| Skewed map on the louvered liquid microchannel | Illustrative | Strip film rises with face flux, with half-gap outer tubes counted at half area. Lane mass sums to the inlet flow to 1e−12, and the lane outlet enthalpies carry the whole duty to 1e−9. |
| R410A microchannel condensing section, prescribed film | Illustrative | Tube flows within the pass differ under the skewed face; outlet spread below 1 mPa. |
| Partly wet Pirompugd model with a face map | Analytical | Validates, as does a staggered R410A condenser with a face map. The partly wet lane solution is checked in [Partly wet face lanes](#partly-wet-face-lanes). |
| Native: dehumidifying R410A evaporator, two circuits, plain-fin channel film; R410A microchannel boiling section with Kim–Bullard dry louvers | Illustrative | Lane films follow flux. The evaporator condenses water with moisture residual below 1e−10 kg/s and predicts no air pressure change. The slab closes energy to 1e−6. |

## Parallel circuit groups on every core

Air-independent circuit groups march on separate threads. Before each Newton Jacobian, the column trials are rated together. Native CoolProp does not serialize every call: each thread leases its own `AbstractState` handle, and the phase comes from the solved state. All results are illustrative.

Two tests check this:
- `illustrative_circuit_groups_rate_identically_on_one_thread_and_many` (illustrative) rates a three-circuit R410A condenser, cross-parallel and cross-counterflow. It compares the full JSON report from a one-thread worker pool with the report from all cores, byte for byte.
- `analytical_native_parallel_flashes_match_serial_and_phase_si` (analytical) flashes 55 R410A pressure–temperature and pressure–enthalpy states on 8 threads, 20 times each. Every state matches the serial result bit for bit. Each phase from the solved state matches `PhaseSI`, allowing for endpoint states the flash places on the saturation boundary.

## Air-independent circuit groups and balancing progress

A coil with many parallel circuits is rated many times while the flows between the circuits are balanced. All results here are illustrative.

Three measures keep this short and visible:
- **Progress during balancing:** balancing trials report their progress, and the desktop shows "Balancing circuit flows · trial N · done/total cells".
- **Air-independent groups:** circuits that share no tube position, directly or through another circuit, form air-independent groups. A balancing trial re-rates only the groups whose flows changed and reuses the four most recent results of each group.
- **Cross-counterflow coupling:** sweeps start from the latest interface states. The interface tolerance adds four times the air enthalpy resolution of the cell heat balances to 10⁻⁸ J/kg.

The illustrative test `illustrative_balancing_trials_report_progress_before_the_recorded_sweep` checks the progress sequence on a three-circuit R410A condenser:
- balancing trials report numbered progress before the recorded sweep;
- trial numbers never decrease;
- the recorded sweep finishes at its full cell count.

## Reverse local heat flow and cell tolerances

In a cross-parallel condenser the hot vapor of the air-inlet row can heat the air above the condensing temperature. The refrigerant in later rows then takes up heat from the air. All cases are illustrative.

Two rules cover this and very fine meshes:
- **Reverse heat flow:** condenser cells may carry negative duty with the same dry crossflow effectiveness, and re-cross zone boundaries in reverse.
- **Tolerance floor:** each round-tube cell tolerance has a floor of 10⁻¹³ of its enthalpy flow and 10⁻¹¹ of its absolute pressure, which is what the property evaluations resolve.

Native CoolProp states are solved once with the low-level `AbstractState` API. The test `analytical_native_cached_states_match_high_level_props` checks vapor, liquid and both saturation endpoints against `PropsSI` to 10⁻⁹ relative.

The illustrative test `illustrative_preheated_air_returns_heat_to_the_refrigerant` covers an R410A coil fed at 85 °C with 37 °C air. It requires reverse-duty cells whose air stays at or above the refrigerant, and closes energy to 10⁻⁶ W. The condenser-fan guard test carries local reverse heat flow through its fan trials, and stops when the air is warmer than the dew point.

## Low-flow condensers, subcooled entry and wet louvers

These six illustrative cases use ideal moist air. The subcooled microchannel evaporators and the wet louver examples use CoolProp 8.0.0, and the low-Froude condensers embedded phase-resolved tables.

| Case | Refrigerant | Heat to air (W) | Refrigerant pressure loss (Pa) | Outlet state |
| --- | --- | ---: | ---: | --- |
| 5.8 mm low-Froude round condenser | R32 | 221.101 | 40.597 | 8.53 K subcooling |
| 5.8 mm low-Froude round condenser | R410A | 155.147 | 21.459 | 9.72 K subcooling |
| Microchannel subcooled entry | R32 | −405.867 | 14219.896 | 0.37968 vapor quality |
| Microchannel subcooled entry | R410A | −449.987 | 16304.771 | 0.60793 vapor quality |
| Fully wet microchannel louvers | R32 | −60.347 | 3380.946 | 0.03575 kg/h condensate |
| Fully wet microchannel louvers | R410A | −57.664 | 2647.232 | 0.03385 kg/h condensate |

In four-grid runs at 8, 16, 32 and 64 segments per straight tube, the final refinement changed duty by at most 0.11% and refrigerant pressure loss by at most 0.36%. Automated checks reconstruct both liquid bubble boundaries from the accepted absolute pressures, compare wet-louver j and f with scalar calculations, recover air pressure including the drain mass, confirm the fitted range checks, and verify that dryout is rejected. The two fully wet air pressure drops were 72.05 and 72.18 Pa. The low-Froude cases crossed the 0.99 quality boundary and recovered subcooled liquid.

The illustrative R410A vertical-header diagnostic used 938 kPa absolute, 0.40 inlet quality and 5 g/s split across five equal specified total flows. The calculated outlet qualities in order were 0.56775, 0.40021, 0.26141, 0.29592 and 0.47471. Separate phase mass residuals stayed under 5 × 10⁻¹⁹ kg/s. The regression uses the published liquid take-off equation and reconstruction at the same input state. These are analytical and illustrative checks. The corresponding outputs require matched measured qualification for production use. [Zou and Hrnjak (2013)](https://doi.org/10.1016/j.ijrefrig.2013.04.021)

```powershell
thermocoil mesh examples/r32-subcooled-microchannel-evaporator.thermocoil.json --segments 8,16,32,64
thermocoil mesh examples/r410a-predicted-wet-louver.thermocoil.json --segments 8,16,32,64
thermocoil mesh examples/dry-r410a-low-flow-condenser.thermocoil.json --segments 8,16,32,64
thermocoil header-distribution examples/r410a-vertical-header-distribution.json
```

## Full-path microchannel condensers

The two illustrative dry louvered slabs have two ideal mixing passes, two identical tubes per pass, a 0.8571 mm port hydraulic diameter, a nominal port mass flux of 170 kg/(m²·s) and a 2.5 MPa absolute inlet at 58 °C. Both use a prescribed sensible film of 34 W/(m²·K). The checks resolve the dew and bubble interfaces at the local absolute pressure, reconstruct the air heat from each portion's allocated dry-air flow and verify enthalpy mixing after each pass. The same-pass tubes copy representative results with different physical tube identifiers and reproduce the same phase-zone lengths.

| Refrigerant | Cells per tube | Heat to air (W) | Refrigerant pressure loss (Pa) | Dew distance (m) | Bubble distance (m) |
| --- | ---: | ---: | ---: | ---: | ---: |
| R32 | 12 | 1007.683 | 23377.592 | 0.46708 | 3.70352 |
| R32 | 24 | 1006.837 | 23380.920 | 0.47130 | 3.70694 |
| R32 | 48 | 1007.359 | 23355.693 | 0.46409 | 3.70351 |
| R32 | 96 | 1008.142 | 23342.584 | 0.46032 | 3.70174 |
| R32 | 192 | 1008.529 | 23336.432 | 0.45844 | 3.70084 |
| R32 | 384 | 1008.727 | 23328.625 | 0.45750 | 3.70036 |
| R410A | 12 | 762.217 | 13157.675 | 0.40220 | 2.77998 |
| R410A | 24 | 761.869 | 13231.144 | 0.40754 | 2.78479 |
| R410A | 48 | 761.769 | 13210.852 | 0.40119 | 2.78186 |
| R410A | 96 | 762.202 | 13201.425 | 0.39774 | 2.78023 |
| R410A | 192 | 762.413 | 13196.747 | 0.39600 | 2.77937 |
| R410A | 384 | 762.517 | 13190.727 | 0.39513 | 2.77890 |

Distances follow the refrigerant, including the first 2 m pass before the bubble boundary. In the last refinement, duty changed by at most 0.020% and pressure loss by at most 0.046%. Energy residuals stayed below 1.3 × 10⁻¹¹ W and momentum residuals below 0.00011 Pa. At 48 cells, the sum of the signed acceleration terms matched the independent endpoint calculation G²(1/ρ_out − 1/ρ_in) within 6 × 10⁻¹⁴ Pa for both equal-flow slabs. Native CoolProp 8.0.0 and the embedded tables differed by at most 0.033 W in duty and 0.77 Pa in refrigerant pressure loss.

The outlets are subcooled by 7.45 K and 17.08 K. CSV and XLSX exports preserve the three zone labels, and the XLSX snapshot restores the original input.

A separate illustrative wet R410A microchannel test used two ideal-header passes with 0.13 m tubes and the characterized film from the existing wet example. It predicted 252.629 W of air cooling, approximately 0.0844 kg/h of drained condensate and 0.42872 outlet vapor quality. Whole-coil energy residual magnitude was below 0.45 µW. These illustrative cases establish conservation and sensitivity to the mesh. Experimental qualification still needs matched refrigerant inlet and outlet states, tube flow and coil-side pressure drop. [Measurement context](pardo-2019-coil-observations.md)

```powershell
thermocoil mesh examples/r32-full-microchannel-condenser.thermocoil.json --segments 12,24,48,96,192,384
thermocoil mesh examples/r410a-full-microchannel-condenser.thermocoil.json --segments 12,24,48,96,192,384
```

## Full-path evaporators and two-phase finned microchannels

The full-path evaporators and microchannel boiling use CoolProp 8.0.0, and the microchannel condensers embedded HEOS properties. Automated checks confirmed that the full paths began as subcooled liquid, crossed bubble and dew at the local saturation enthalpies, included saturated boiling and partial dryout, and discharged superheated vapor. Wet air was remixed conservatively in the split cells. The reference profiles placed modeled complete dryout at the dew endpoint. The high-quality R134a regression still resolves a separate mist region. All cases in the table are illustrative.

| Coil | Fluid | Air duty (W) | Refrigerant pressure loss (Pa) | Outlet superheat (K) | Drain (kg/h) |
| --- | --- | ---: | ---: | ---: | ---: |
| Full dry round-tube evaporator | R32 | −2339.454 | 47729.927 | 23.224 | 0 |
| Full dry round-tube evaporator | R410A | −1701.131 | 30479.873 | 25.441 | 0 |
| Full wet round-tube evaporator | R32 | −2383.530 | 49906.948 | 27.525 | 0.61902 |
| Full wet round-tube evaporator | R410A | −1716.345 | 31256.089 | 26.754 | 0.30952 |
| Dry saturated microchannel condenser | R32 | 42.835 | 3847.095 | — | 0 |
| Dry saturated microchannel condenser | R410A | 44.704 | 2676.050 | — | 0 |
| Dry saturated microchannel boiling | R32 | −133.159 | 3850.053 | — | 0 |
| Dry saturated microchannel boiling | R410A | −128.826 | 3120.718 | — | 0 |
| Wet saturated microchannel boiling | R32 | −176.188 | 4102.993 | — | 0.06314 |
| Wet saturated microchannel boiling | R410A | −167.996 | 3368.463 | — | 0.05764 |

For the ten examples, whole-coil energy residuals stayed under 9 µW and momentum residuals under 0.008 Pa. Moisture residuals in the wet cases stayed below 10⁻¹² kg/s. Three-mesh studies at 24, 48 and 96 cells per tube changed final duty by 0.0309% for the full dry R32 case, 0.00301% for the full wet R410A case, 0.000000317% for the R32 microchannel condenser and 0.0000114% for the wet R410A microchannel evaporator between the last two meshes. The three-tube microchannel test confirmed unequal edge and interior loads with a common pressure-balanced outlet. Additional wet boiling runs exercised both the plain and wavy web-fin geometries with prescribed characterization.

An independent scalar calculation used direct CoolProp midpoint saturation properties and the original Kim–Mudawar equations to reconstruct wall heat flux, film and friction for the cells of the first tube in each wet microchannel case. Maximum relative differences in film and straight friction were below 7 × 10⁻¹⁵. The reconstruction verified the implemented equations. It did not compare with measured heat-transfer and pressure data for those two illustrated coils. [Original pre-dryout film](https://doi.org/10.1016/j.ijheatmasstransfer.2013.04.014) · [Original boiling friction](https://engineering.purdue.edu/mudawar/files/articles-all/2013/2013-03.pdf)

The published CETIAT collection adds 20 independent measured operating points. These points characterize a different coil and are archived for a matched future comparison. [Measurement data and provenance](pardo-2019-coil-observations.md)

```powershell
thermocoil mesh examples/r32-full-evaporator.thermocoil.json --segments 24,48,96
thermocoil mesh examples/r410a-wet-full-evaporator.thermocoil.json --segments 24,48,96
thermocoil mesh examples/r32-saturated-microchannel-condensing.thermocoil.json --segments 24,48,96
thermocoil mesh examples/r410a-wet-microchannel-boiling.thermocoil.json --segments 24,48,96
```

## Saturated boiling and custom mixtures

The property layer accepts custom mixtures. The CoolProp documentation mixture of R32 and R125 at 300 K and 101325 Pa returned 2.986885754 kg/m³, and the predefined `R410A.mix` 2.986886597 kg/m³. Both names recovered the reference temperature from pressure–enthalpy and pressure–entropy. [CoolProp mixture example](https://coolprop.org/coolprop/HighLevelAPI.html#user-defined-mixtures)

The two partly wet examples have 6 mm bore, 0.6 m straight length, 350 kg/(m²·s), 1055 kPa absolute at inlet and 0.20 inlet vapor mass quality. Air enters at 28 °C and 40% relative humidity with 0.08 kg/s dry-air flow and a specified 35 W/(m²·K) film. Conditions and balances are illustrative and use no measured coil data.

| Fluid | Segments per leg | Heat to air (W) | Refrigerant pressure loss (Pa) | Wet contact (%) | Drain (kg/h) |
| --- | ---: | ---: | ---: | ---: | ---: |
| R32 | 8 | −132.25273 | 1874.11375 | 39.419 | 0.007276 |
| R32 | 16 | −132.25225 | 1874.10381 | 39.419 | 0.007276 |
| R32 | 32 | −132.25214 | 1874.10138 | 39.419 | 0.007276 |
| R32 | 64 | −132.25210 | 1874.10072 | 39.419 | 0.007276 |
| R410A | 8 | −118.63182 | 1405.56371 | 13.795 | 0.001694 |
| R410A | 16 | −118.63763 | 1405.57187 | 13.802 | 0.001696 |
| R410A | 32 | −118.63756 | 1405.57073 | 13.802 | 0.001696 |
| R410A | 64 | −118.63754 | 1405.57046 | 13.802 | 0.001696 |

Energy residuals stayed below 8 µW and moisture residuals below 4 × 10⁻¹⁹ kg/s in the mesh results. At 16 cells the momentum residual magnitude stayed below 0.001 Pa. Dry bare-tube cases at 15% relative humidity and a specified 250 W/(m²·K) film gave 67.488 W and 63.307 W cooling for R32 and R410A, respectively. Separate 62% relative humidity bare-tube runs with dehumidification gave fully wet contact and respective drain flows of 0.08646 and 0.07668 kg/h. Automated coverage independently checks fin area, frontal blockage, half-span efficiency and the application of supplied enhanced-fin data.

A separate scalar evaluation called the native C ABI directly at each midpoint and reconstructed the Shah film and Müller–Steinhagen–Heck friction from the accepted pressure and enthalpy states. For all 32 partly wet cells, the relative differences stayed below 1.3 × 10⁻¹⁴ for the boiling film and 4.2 × 10⁻¹⁵ for straight-tube friction. The reconstructed local wall heat flux was 11.54–11.82 kW/m² for R32 and 10.47–10.56 kW/m² for R410A. These checks verify the equations and their integration. Independent as-built coil measurements remain open.

These runs need native CoolProp.

```powershell
thermocoil mesh examples/r32-partly-wet-boiling.thermocoil.json --segments 8,16,32,64
thermocoil mesh examples/r410a-partly-wet-boiling.thermocoil.json --segments 8,16,32,64
```

## Dry hot-water coil

The illustrative 16-segment-per-leg case has 24 straight legs and 384 cells. It gives 4329.8179 W sensible heat to air, 39.718 °C mixed air outlet, 49.672 °C tube-fluid outlet, and 115.9110 kPa tube-fluid pressure loss. The energy residual is 7.3 × 10⁻¹² W and the pressure residual 9.5 × 10⁻⁴ Pa. The serial path assigns the same mass flow to every cell. The air humidity ratio is conserved.

| Segments per leg | Heat to air (W) | Change relative to current mesh |
| ---: | ---: | ---: |
| 8 | 4329.3906 | — |
| 16 | 4329.8179 | 0.00987% |
| 32 | 4330.0315 | 0.00493% |
| 64 | 4330.1382 | 0.00246% |
| 128 | 4330.1915 | 0.00123% |

The HEOS water table was evaluated at the 680 interpolated cell midpoints independently of its nodes. Maximum sampled relative errors against direct CoolProp calculations were 0.00128% for enthalpy, 0.00958% for entropy, 0.000191% for density, 0.01968% for viscosity, 0.00100% for conductivity and 0.000517% for specific heat. These are observed midpoint errors over the stated domain.

## Dry R134a condensing section

The results below are illustrative. The inputs use 1020 kPa absolute, 0.020 kg/s of refrigerant at inlet quality 0.900, and 0.24 kg/s of dry air at 22 °C. The model computes 1821.8032 W of sensible heat to air, 29.455 °C mixed air outlet, 38.188 °C refrigerant outlet, and net R134a condensation of 10.9189 g/s. Vapor quality falls to 0.35406. The fluid pressure change is 51.90052 kPa, including friction of 38.74640 kPa, prescribed bends of 14.73584 kPa, and acceleration recovery of 1.58172 kPa. The air humidity ratio is unchanged.

| Segments per leg | Heat to air (W) | Fluid pressure loss (kPa) |
| ---: | ---: | ---: |
| 8 | 1821.803606 | 51.900543 |
| 16 | 1821.803187 | 51.900521 |
| 32 | 1821.803032 | 51.900518 |
| 64 | 1821.802967 | 51.900518 |
| 128 | 1821.802938 | 51.900518 |

Capacity changed by 0.00000159% between the last two grids in this case. The tests independently evaluate the Shah and Müller–Steinhagen and Heck equations, the single-cell exponential temperature solution, the mixture specific-volume lever rule, serial phase mass and energy balances, and rejection of Regime II, reverse heat flow and phase crossings. The largest observed relative error at 160 interpolated pressure midpoints against direct CoolProp 8.0.0 calls was 0.000407% across the tabulated properties. This is a sampled property interpolation result. No experimental coil measurements were used.

## Complete dry R134a condenser

The illustrative complete path starts at 65 °C and 1020 kPa absolute with 0.020 kg/s R134a and 0.60 kg/s of dry air at 22 °C. At 16 cells per leg it delivers 4032.642 W to air with 73.8107 kPa refrigerant pressure loss and 5.2131 K outlet subcooling. The energy and momentum balance magnitudes are 1.3 × 10⁻¹¹ W and 4.3 × 10⁻⁴ Pa. Three split cells produce 387 exported pieces from 384 nominal cells.

| Cells per leg | Duty (W) | Fluid loss (kPa) | Dew point (m) | Shah transition (m) | Bubble point (m) |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 4 | 4027.7269 | 74.1660 | 2.38593 | 22.32049 | 24.01621 |
| 8 | 4030.9993 | 73.9315 | 2.35032 | 22.26970 | 23.96402 |
| 16 | 4032.6416 | 73.8107 | 2.33248 | 22.24410 | 23.93766 |
| 32 | 4033.4547 | 73.7523 | 2.32367 | 22.23150 | 23.92468 |
| 64 | 4033.8567 | 73.7242 | 2.31932 | 22.22533 | 23.91832 |
| 128 | 4034.0575 | 73.7100 | 2.31715 | 22.22224 | 23.91513 |

Duty changed by 0.00498% from 64 to 128 cells per leg. Each boundary moved by 3.2 mm or less across that refinement. Analytical checks include the Shah gravity film contribution and regime boundary, single-phase P–T/P–H inversion, saturation endpoint identity and piecewise length and heat closure. The 1845-state HEOS table was checked at 1800 pressure and temperature-offset cell midpoints. The largest sampled relative error was 0.0491% in specific heat. These are property interpolation and numerical verification results. Experimental validation is pending.

## Dry R32 and R410A condensers

The illustrative projects use 24 horizontal legs, 8.0 mm tube IDs, 0.020 kg/s refrigerant at 2,450 kPa absolute and 333.15 K, and a prescribed dry air film. The R32 legs are 1.60 m long and the R410A legs are 1.10 m long. Both projects condense 0.020 kg/s. At 16 cells per leg, each splits three cells and reports 387 segments. [R32 project](../examples/dry-r32-condenser.thermocoil.json) · [R410A project](../examples/dry-r410a-condenser.thermocoil.json)

| Fluid | Duty (W) | Tube loss (kPa) | Outlet subcooling (K) | Dew point (m) | Shah transition (m) | Bubble point (m) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| R32 | 5666.4092 | 65.6915 | 4.4647 | 2.89953 | 33.37135 | 35.59526 |
| R410A | 4133.8483 | 27.9093 | 9.9183 | 2.48724 | 18.64105 | 20.20752 |

At 16 cells per leg the total energy and momentum residual magnitudes stay below 10⁻¹⁰ W and 10⁻³ Pa. An independent scalar calculation evaluated properties through CoolProp 8.0.0 and reconstructed each two-phase segment's Shah film coefficient and Müller–Steinhagen–Heck straight friction. The maximum relative differences were `1.47 × 10⁻⁶` and `2.61 × 10⁻⁶`, respectively. The largest difference between a saved boundary enthalpy and its direct HEOS reconstruction was under 0.018 J/kg. The direct R410A dew-to-bubble glide at 2,450 kPa absolute was 0.119619 K. At eight cells per leg, replacing the tables with native CoolProp changes R32 duty by 0.0571 W and tube loss by 4.70 Pa. The corresponding R410A changes are 0.1460 W and 2.68 Pa. [Shah (2009)](https://www.mmshah.org/publications/condensation%20corr%2009.pdf) · [Müller–Steinhagen and Heck (1986)](https://doi.org/10.1016/0255-2701(86)80008-3) · [CoolProp 8.0.0](https://github.com/CoolProp/CoolProp/releases/tag/v8.0.0)

| Cells per leg | R32 duty (W) | R32 tube loss (kPa) | R410A duty (W) | R410A tube loss (kPa) |
| ---: | ---: | ---: | ---: | ---: |
| 4 | 5662.0566 | 65.85658 | 4130.7819 | 27.99509 |
| 8 | 5664.9749 | 65.74319 | 4132.8346 | 27.93723 |
| 16 | 5666.4092 | 65.69145 | 4133.8483 | 27.90930 |
| 32 | 5667.1308 | 65.66366 | 4134.3498 | 27.89571 |
| 64 | 5667.4868 | 65.65075 | 4134.5988 | 27.88903 |

Every mesh retained the three boundaries. From 32 to 64 cells per leg, the largest duty change was 0.356 W and the largest pressure-loss change was 12.911 Pa. The `mesh` command reproduces the five meshes. Set `fluid.backend` to `cool_prop`, retain `air.backend = ideal_moist_air`, and use eight cells per leg for the native comparison.

For measured context, six approximately digitized R32 points from Jung et al., reproduced in Shah's Figure 4, cover qualities of approximately 0.40–0.90 at 313.15 K, 8.8 mm ID and 300 kg/(m²·s). The independent Regime I calculation overpredicted all six local film coefficients, with an approximate mean absolute percentage error of 11.2%. This is a standalone tube comparison drawn from Shah's comparison dataset. For R410A, Shah's Table 1 reports mean absolute deviations of 5.9% for the 27 Jung et al. points and 29.8% for the seven Cavallini et al. points. The finned-coil ratings are illustrative, and independent complete-coil measurements remain open. [Jung et al. R32 experiment](https://www.sciencedirect.com/science/article/abs/pii/S0140700702000828) · [Shah (2009), Fig. 4 and Table 1](https://www.mmshah.org/publications/condensation%20corr%2009.pdf)

## Staggered refrigerant condensers

A prescribed film equal to the calculated one returns identical duty and refrigerant pressure loss.

These illustrative ratings use 24 smooth horizontal tube legs, uniform inlet air at 101,325 Pa absolute, embedded refrigerant properties, ideal moist air and the published Wang dry plain-fin correlations. At 16 cells per leg, each rating reports 387 resolved segments across the dew boundary, the Shah Regime I-to-II transition and the bubble boundary. The R410A fixture uses a 0.90 m leg to preserve the local temperature approach through subcooling with the predicted film. [R134a project](../examples/dry-r134a-staggered-condenser.thermocoil.json) · [R32 project](../examples/dry-r32-staggered-condenser.thermocoil.json) · [R410A project](../examples/dry-r410a-staggered-condenser.thermocoil.json)

| Fluid | Duty (W) | Refrigerant loss (kPa) | Core static air loss (Pa) | Bank air film (W/(m²·K)) | Outlet subcooling (K) |
| --- | ---: | ---: | ---: | ---: | ---: |
| R134a | 4128.466 | 54.923 | 29.469 | 61.595 | 9.251 |
| R32 | 5783.075 | 56.733 | 16.186 | 51.354 | 7.506 |
| R410A | 4161.834 | 20.152 | 41.047 | 67.707 | 10.856 |

An independent scalar calculation agreed within `1 × 10⁻¹³` for the Colburn and surface friction factors, `1 × 10⁻¹¹ W/(m²·K)` for the film and `1 × 10⁻⁷ Pa` for the static pressure drop using the mixed outlet state. Energy and refrigerant momentum residual magnitudes were below `10⁻¹⁰ W` and 0.002 Pa, respectively. At 4, 8, 16, 32 and 64 cells per leg, all three boundaries were retained. Between 32 and 64 cells per leg, the largest changes across the three fluids were 0.138 W in duty, 23.95 Pa in refrigerant pressure loss and 0.00003 Pa in air pressure loss. These are equation, conservation and refinement checks on illustrative coils. Independent whole-coil measurements remain open. [Wang, Chi and Chang (2000)](https://doi.org/10.1016/S0017-9310(99)00333-6)

## Dry low-flow R134a condenser

The illustrative rating uses four 0.47 m legs of 5.80 mm inside diameter, R134a at 42 kg/(m²·s), 50 °C and 1016.6 kPa absolute, and a prescribed dry air film. At 16 nominal cells per leg it gives 198.206837 W, 73.6128 Pa tube pressure loss, 1.109673 g/s condensed and 3.0152 K outlet subcooling across 67 resolved segments. Dew, quality-0.99 regime change and bubble occur at 0.245492, 0.259793 and 1.501597 m. Energy and momentum residual magnitudes stay below 10⁻¹¹ W and 10⁻³ Pa. [Illustrative project](../examples/dry-r134a-low-flow-condenser.thermocoil.json)

An independent scalar calculation used direct CoolProp 8.0.0 HEOS properties to reconstruct the regime, Shah film and Müller–Steinhagen–Heck friction in every condensing segment. The maximum relative differences were `5.10 × 10⁻⁶` in film and `1.40 × 10⁻⁵` in friction. The largest boundary enthalpy difference from direct HEOS was 0.089 J/kg and the largest segment enthalpy-balance difference was `3.20 × 10⁻¹⁴ W`. The native CoolProp coil rating changes duty by 0.000167 W, tube pressure loss by 0.0042 Pa and subcooling by 0.0015 K. Keep `air.backend = ideal_moist_air` and select `fluid.backend = cool_prop` to reproduce that comparison with the standalone CoolProp library. [Shah's original model](https://doi.org/10.3390/inventions7040114) · [Müller–Steinhagen and Heck](https://doi.org/10.1016/0255-2701(86)80008-3)

| Cells per leg | Duty (W) | Tube loss (Pa) | Dew (m) | Shah transition (m) | Bubble (m) |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 4 | 198.21716 | 73.75364 | 0.243703 | 0.258004 | 1.500061 |
| 8 | 198.18032 | 73.67724 | 0.245626 | 0.259927 | 1.501777 |
| 16 | 198.20684 | 73.61276 | 0.245492 | 0.259793 | 1.501597 |
| 32 | 198.25821 | 73.37983 | 0.242963 | 0.257264 | 1.499036 |
| 64 | 198.28388 | 73.27278 | 0.241706 | 0.256007 | 1.497772 |
| 128 | 198.29687 | 73.21409 | 0.241067 | 0.255369 | 1.497131 |

From 64 to 128 cells per leg, duty changed by 0.01299 W, tube pressure loss by 0.05869 Pa and each boundary by 0.64 mm or less. The tests also resolve an inlet exactly on the quality-0.99 boundary, check the finite saturated-vapor film, and reject a mass flow inside the nominal range whose Froude number is too high.

Nine approximately digitized measured markers reproduced in Shah's Figure 6 cover qualities of about 0.06–0.86 at 40 °C, 5.80 mm ID and 42 kg/(m²·s). The unadjusted implemented equation gives approximately 8.9% mean absolute percentage error and +0.6% mean signed error for those points. The figure compares component data used in the original low-Froude analysis. The finned-coil case is illustrative. Independent near-dew low-Weber, tube-pressure and whole-coil evidence remains limited. [Shah's Figure 6](https://www.mmshah.org/publications/2022%20condensation%20correlation.pdf#page=14) · [Lee and Son's experiments](https://doi.org/10.1007/s00231-010-0603-9)

## Dry stratified R134a condensing section

The illustrative project uses four horizontal 0.47 m legs, 8.38 mm inside diameter, pure R134a at 54.8 kg/(m²·s), 1016.6 kPa absolute and inlet vapor quality 0.80. With the embedded HEOS table and 16 nominal cells per leg, the section rejects 314.966354 W, condenses 1.931997 g/s, and reaches an outlet vapor quality of 0.160783. The resolved Regime II-to-III boundary is at 1.550726 m and vapor quality 0.245722, producing 65 segments. Straight friction is 131.9916 Pa, acceleration pressure is −36.6515 Pa, and the outlet-based pressure loss is 95.3398 Pa. [Illustrative project](../examples/dry-r134a-stratified-condenser.thermocoil.json)

Reconstructing every segment with independent scalar equations and direct CoolProp 8.0.0 properties gave maximum relative differences of `5.63 × 10⁻⁷` for the film and `2.05 × 10⁻⁶` for the straight friction. The reconstructed boundary enthalpy differed by 0.0793 J/kg. Switching the rating to native CoolProp changes duty by 0.0013 W, pressure loss by 0.0005 Pa and outlet quality by about `2.7 × 10⁻⁶`. [Shah (2022)](https://doi.org/10.3390/inventions7040114)

| Cells per leg | Duty (W) | Tube loss (Pa) | II-to-III transition (m) |
| ---: | ---: | ---: | ---: |
| 4 | 314.969837 | 95.348978 | 1.55069714 |
| 8 | 314.967047 | 95.341841 | 1.55072056 |
| 16 | 314.966354 | 95.339818 | 1.55072639 |
| 32 | 314.966175 | 95.339504 | 1.55072790 |
| 64 | 314.966129 | 95.339015 | 1.55072830 |
| 128 | 314.966115 | 95.338350 | 1.55072841 |

Every mesh resolved the same regime change. From 64 to 128 cells per leg, duty changed by `1.35 × 10⁻⁵ W`, tube pressure loss by `6.65 × 10⁻⁴ Pa` and the boundary moved by `1.12 × 10⁻⁷ m`. The tests verify the published boundary and film equations, the resolved change in the full solver, the in-dome quality limits and report provenance.

The 8.38 mm tube experiments provide nearby operating conditions. Figures 9(b) and 10(b) of Ewim and Meyer show horizontal friction estimates around 0.00–0.10 kPa at 75 kg/(m²·s) and around 0.04–0.10 kPa at 50 kg/(m²·s), both near mean quality 0.50. Evaluating the implemented Müller–Steinhagen–Heck friction at the authors' mean reported pressure of 1052 kPa absolute over the 1.71 m pressure-tap span gives about 0.218 and 0.105 kPa, respectively. The plotted values are approximate, and the authors inferred friction from measured total pressure using their momentum correction. This nearby comparison shows pressure-loss uncertainty that the computational agreement does not resolve. Whole-coil validation and pressure measurements at the illustrated 54.8 kg/(m²·s) remain open. [Ewim and Meyer's pressure experiment](https://doi.org/10.1016/j.ijheatmasstransfer.2018.12.161) · [Authors' manuscript, figures 9 and 10](https://repository.up.ac.za/server/api/core/bitstreams/a468cd7f-a773-4fe6-918a-c2065ba45798/content#page=34)

## Low-flow condenser pressure-loss diagnostic

The straight-tube friction derives its liquid-only and vapor-only Reynolds numbers from the hydraulic inputs independently of the film model. Low-flow and stratified ratings identify the friction correlation and distinguish the pressure-loss estimate from its measured support. Validation campaigns can compare straight friction and signed acceleration separately from total loss.

The constant-state probe uses the same production gradient as the complete condenser. Its automated analytical check independently derives the all-liquid and all-vapor Hagen–Poiseuille limits and checks the midpoint mixture expression. The campaign regression checks serial comparison and unavailable component predictions for a parallel circuit.

For published context, Ewim and Meyer used a horizontal 8.38 mm tube with a 1.71 m pressure-tap span and reported a campaign mean saturation pressure of 1052 kPa absolute. Figures 9(b) and 10(b) show friction inferred from the measured pressure difference after applying their momentum correction. At a nominal mean vapor quality of 0.50, the approximate horizontal markers across the plotted wall temperature differences are around 0–110 Pa at 75 kg/(m²·s) and 30–110 Pa at 50 kg/(m²·s). The diagnostic uses zero roughness as a smooth-tube assumption. The experiment's run-specific absolute pressures and inlet/outlet qualities are unavailable in those figures. The comparison quantifies the discrepancy at nominal conditions. [Ewim and Meyer (2019)](https://doi.org/10.1016/j.ijheatmasstransfer.2018.12.161) · [Figures 9–10 and Table 1](https://repository.up.ac.za/server/api/core/bitstreams/a468cd7f-a773-4fe6-918a-c2065ba45798/content#page=34)

| Mass flux (kg/(m²·s)) | Approximate published inferred friction (Pa) | Independent constant-state HEOS calculation (Pa) |
| ---: | ---: | ---: |
| 50 | 30–110 | 102.68 |
| 75 | 0–110 | 210.42 |

The 75 kg/(m²·s) prediction exceeds even the upper plotted estimate by about 100 Pa. Substituting the illustrated coil's roughness of 1.5 µm raises the predictions to roughly 105 and 218 Pa. The source reports a maximum pressure-drop uncertainty of 9%. The plotted ranges reflect variation across test conditions and graph reading, and carry no assigned standard uncertainty. Matched tests would require the exact pressure and quality endpoints and enough information to compare the momentum reduction. The same command can run R32 and R410A component calculations in their property envelopes. Matched low-flow data are still required to qualify those refrigerants and widen their rating ranges. [Li et al. experimental study](https://doi.org/10.1016/j.ijheatmasstransfer.2023.124419)

The command line reproduces the four independent CoolProp 8.0.0 scalar calculations. Native relative differences were below `1 × 10⁻⁹`, and the largest embedded-table difference was `6.2 × 10⁻⁷`. The illustrative R32 and R410A cases used 2450 kPa absolute, 50 kg/(m²·s), quality 0.50, an 8.0 mm bore and a 1.71 m smooth span. They gave 81.527 and 56.546 Pa, respectively. Those values verify the computation and provider handling.

Reproduce the nominal smooth-tube comparison with `thermocoil` on your PATH:

```powershell
50, 75 | ForEach-Object {
    thermocoil condenser-friction --fluid r134a --pressure-pa-absolute 1052000 --vapor-mass-quality 0.5 `
        --mass-flux-kg-m2s $_ --inside-diameter-m 0.00838 --roughness-m 0 --length-m 1.71
}
```

## Dry R134a evaporating section

The shared dry-surface check fails if the humidity ratio, dew point or estimated surface bound is invalid.

The illustrative evaporating section uses 0.020 kg/s R134a at 455 kPa absolute and quality 0.160, with 0.24 kg/s dry-air flow at 31 °C and 20% relative humidity. At 16 cells per leg the computed sensible cooling is 1270.856 W, with an air outlet of 25.790 °C and unchanged humidity ratio. The refrigerant exits at 404.403 kPa absolute, 9.256 °C and quality 0.51523. Net vapor mass generation is 7.1047 g/s. The 50.59690 kPa pressure loss consists of 28.08312 kPa of friction, 19.57011 kPa of bends and 2.94367 kPa of acceleration.

| Cells per leg | Heat to air (W) | Refrigerant pressure loss (kPa) |
| ---: | ---: | ---: |
| 4 | −1270.854157 | 50.59688281 |
| 8 | −1270.854778 | 50.59687657 |
| 16 | −1270.855588 | 50.59689842 |
| 32 | −1270.856112 | 50.59691553 |
| 64 | −1270.856407 | 50.59692566 |
| 128 | −1270.856562 | 50.59693112 |

The last refinement changed capacity by 0.0000122%. At the default mesh, whole-coil energy and momentum residual magnitudes are 8.6 × 10⁻¹² W and 1.4 × 10⁻³ Pa. Export verification independently reconstructed both stream energy balances and checked the 384 JSON and CSV segments, total straight length and pressure terms.

Analytical tests independently evaluate Shah's convection, bubble-suppression and surface-tension terms, the exponential air-temperature solution of a saturated cell and the sign and magnitude of homogeneous acceleration. Additional checks cover pressure–enthalpy inlet equivalence, a boiling duty that would exceed the quality range, superheated inlet rejection, wet-surface rejection, reverse heat transfer, and the pressure floor in straight cells and bends. The 51-node HEOS extension was compared with direct CoolProp 8.0.0 property calls at 50 midpoint pressures. The largest sampled relative error was 0.00110% in liquid viscosity.

## High-quality dry R134a evaporator

Condenser inlet classification uses saturation enthalpy at the inlet pressure. A regression test relabels the same saturated-vapor endpoint as gas and confirms identical duty and pressure loss.

The illustrative evaporator has 24 straight 0.42 m legs, a 13.84 mm tube ID, 0.060 kg/s of R134a entering at 590 kPa absolute and quality 0.65, and 1.60 kg/s of dry air entering at 44 °C and 13% relative humidity. The prescribed air film is 65 W/(m²·K). The default mesh resolves annular boiling, partial dryout, mist and superheat. It produces 385 pieces from 384 nominal cells, including one two-piece cell at saturated vapor.

At the default mesh the rating gives 4304.319 W of sensible cooling, 86.69417 kPa pressure loss, 21.000 g/s of net evaporation and 11.3854 K outlet superheat. Saturated vapor occurs 7.90344 m along the fluid path at 522.208 kPa absolute. The 41.362 °C mixed-air outlet retains the inlet humidity ratio. Friction, bends and acceleration contribute 42.97620, 40.46201 and 3.25597 kPa respectively. Whole-coil energy and momentum residual magnitudes are 6.8 × 10⁻¹¹ W and 1.3 × 10⁻³ Pa. CSV and JSON exports were checked by independently summing length, duty and pressure contributions and reconstructing both stream energy balances.

| Cells per leg | Heat to air (W) | Refrigerant loss (kPa) | Saturated vapor (m) |
| ---: | ---: | ---: | ---: |
| 4 | −4299.066445 | 86.687640 | 7.90262574 |
| 8 | −4302.549267 | 86.691966 | 7.90326104 |
| 16 | −4304.318954 | 86.694171 | 7.90344047 |
| 32 | −4305.218306 | 86.695265 | 7.90349928 |
| 64 | −4305.670375 | 86.695879 | 7.90351600 |
| 128 | −4305.897102 | 86.696213 | 7.90352075 |

Duty changed by 0.00527% on the last refinement. The vapor boundary moved about 4.8 µm on that refinement and 0.90 mm across the full study. Independent analytical calculations for an illustrative state at 10 kW/m² give dryout inception and completion qualities of 0.875627 and 0.925467. The tests reproduce these values, the three film branches and continuity across both dryout limits. They also verify saturated-vapor enthalpy at the cell split, an inlet already at saturated vapor, and rejection of wet surfaces, reverse heat flow and out-of-range quality or heat flux. The 780-state vapor grid was evaluated at 750 off-node midpoint conditions against direct HEOS 8.0.0 calls. The largest sampled relative error was 0.01901% in specific heat.

## Bare-tube chilled-water dehumidification

Single-phase P–H evaluation verifies the requested coordinates and positive local temperature before using the properties. A regression test introduces a provider pressure mismatch and confirms that rating fails.

The illustrative bare-tube case has 24 straight 0.85 m legs and 8 mm inside diameter. Liquid water enters at 7 °C and 380 kPa absolute with mass flow 0.060 kg/s. Inlet air is 27 °C and 32% relative humidity at 101.325 kPa absolute, with 0.16 kg/s dry-air flow. The prescribed air film is 60 W/(m²·K). The case rated 159 dry, 3 partly wet and 222 fully wet cells.

The rating gives 620.577 W of air cooling, 602.256 W sensible and 18.320 W latent, and 0.0262177 kg/h condensate. The coolant gained 620.337 W and the drain carried 0.239659 W. The outlet humidity ratio is 7.04123 g/kg dry air at 23.308 °C. The coolant leaves at 9.480 °C with 73.5411 kPa pressure loss. The whole-coil energy, momentum and water residual magnitudes were 1.30e−5 W, 1.33e−3 Pa and 4.16e−19 kg/s respectively. Independent CSV and JSON checks summed the 384 cell duties and drain terms and reconstructed stream energy and moisture changes.

| Cells per leg | Heat to air (W) | Coolant loss (kPa) | Condensate (kg/h) | Wet contact (%) |
| ---: | ---: | ---: | ---: | ---: |
| 4 | −620.5768132 | 73.54113781 | 0.026217328 | 58.233464 |
| 8 | −620.5768959 | 73.54113614 | 0.026217628 | 58.102755 |
| 16 | −620.5768927 | 73.54113564 | 0.026217666 | 58.105665 |
| 32 | −620.5768968 | 73.54113554 | 0.026217683 | 58.114157 |
| 64 | −620.5768981 | 73.54113552 | 0.026217688 | 58.112055 |
| 128 | −620.5768984 | 73.54113551 | 0.026217689 | 58.112041 |

From 64 to 128 cells per leg, the capacity and condensate flow each changed by less than 0.001%. Independent analytical tests verify the humidity and enthalpy trajectories for an isothermal wet surface and locate the dry-to-wet contact fraction from the dry exponent and dew point. Additional illustrative tests exercise fully dry and fully wet operation, rejection of finned operation, and sensible-only agreement with the dry solver in a noncondensing limit. This evidence is analytical and illustrative. No experimental coil data were used.

## Wet and partly wet plate fins

Wet integration checks every sampled bulk-air state for supersaturation and retries an inadmissible stage with a smaller step.

The illustrative plain plate-fin coil has 24 straight 0.48 m legs, 9.52 mm tube OD, 8 mm ID, and 0.12 mm aluminum fins at 2.54 mm pitch. It uses 0.080 kg/s of liquid water at 7 °C and 420 kPa absolute and 0.23 kg/s of dry air at 27 °C, 52% relative humidity and 101.325 kPa absolute. The prescribed external sensible film is 52 W/(m²·K). The default axial mesh rated 225 fully wet and 159 partly wet fin cells.

The rating gives 2407.671 W of air cooling, of which 1917.229 W was sensible and 490.442 W was latent. The case produced 0.699010 kg/h of condensate with 84.979% wet fin area, 86.016% total wet contact and 69.393% mean fin efficiency. Coolant heat gain was 2396.814 W and drain enthalpy was 10.857 W. The coolant pressure loss was 75.872 kPa. Whole-rating energy, momentum and moisture residual magnitudes were 6.26e−6 W, 2.75e−3 Pa and 5.42e−20 kg/s. JSON and CSV were checked by summing all 384 cell duties and condensate terms, recalculating the stream balances, and averaging the exported fin diagnostics.

| Cells per leg | Heat to air (W) | Condensate (kg/h) | Wet fin area (%) | Fin efficiency (%) |
| ---: | ---: | ---: | ---: | ---: |
| 4 | −2407.678253 | 0.699014995 | 84.982315 | 69.392967 |
| 8 | −2407.672405 | 0.699011141 | 84.979386 | 69.393134 |
| 16 | −2407.670955 | 0.699010188 | 84.978725 | 69.393176 |
| 32 | −2407.670591 | 0.699009946 | 84.978506 | 69.393186 |
| 64 | −2407.670499 | 0.699009884 | 84.978499 | 69.393189 |
| 128 | −2407.670477 | 0.699009871 | 84.978483 | 69.393189 |

The last refinement changed cooling and condensate flow by less than 0.00001% each. Radial verification solves the same continuous annular boundary-value equations independently by shooting from the adiabatic edge with 3000 RK4 intervals in log radius and bisecting the tip temperature to close base energy. The illustrative reference uses radii of 4.76 and 13.34 mm, uniform thickness 0.12 mm, conductivity 193 W/(m·K), external film 60 W/(m²·K), exposed tube and fin areas of 0.012 and 0.10 m², and inner resistance 0.08 K/W. Air and coolant temperatures are 27 and 7 °C at 101.325 kPa air pressure. At 18%, 49% and 62% relative humidity, the references are dry, partly wet and fully wet. The production radial mesh matches the reference base and tip temperatures within 0.005 K, wet fin area within 0.2 percentage points and efficiency within 0.05 percentage points. The 96-node reference comparison matches tip temperatures within 0.0004 K. The generated saturation grid was checked against 720 direct provider midpoint evaluations across 60, 101.325 and 110 kPa absolute, with an absolute humidity-ratio error below 1e−9 kg/kg dry air.

## Predicted airside film and core pressure

The wet-onset calculation evaluates the wall-temperature drop directly with `expm1`. An analytical small-NTU test checks that it retains the correct onset.

An independent scalar evaluation at collar Reynolds number 1500 on the four-row sample #4 pitches gives dry `j = 0.01352689` and `f = 0.04997148`, and wet `j = 0.01295785` and `f = 0.08035617`. The wet friction factor is 60.8% higher at this reference point. This agrees with the lower end of the approximately 60–120% uplift reported for that geometry in the measured comparison in Fig. 5. The calculated factors are equation verification. The comparison uses the authors' reported trend from their own experiment. Independent full-coil validation is pending. [Dry equations](https://doi.org/10.1016/S0017-9310(99)00333-6) · [Wet equations and measurements](https://doi.org/10.1115/1.2824075)

ASHRAE transport checks reproduced dry and saturated table nodes at 20 and 30 °C. At the intermediate saturated points at 25 and 55 °C, interpolated viscosity and conductivity each agreed within 0.4% with the published tabulation. An analytical staggered case with 31.75 × 12.4 mm pitches selected the diagonal minimum section at 0.04788656 m², verified against the specified dimensions, with 0.05522342 m² at the transverse tube plane. Additional regressions exercise geometry, atmospheric pressure, Reynolds and partly wet applicability gates. [ASHRAE Table 5](https://handbook.ashrae.org/handbooks/F25/SI/F25_Ch01/F25_Ch01_si.aspx)

The illustrative examples use four staggered rows, six tubes per row, 0.48 m legs, 25.4 × 22 mm pitch, 10.23 mm collar diameter and 0.13 mm fins spaced at 2.03 mm. Each has 0.19 kg/s dry air entering at 101.325 kPa absolute. The dry case uses 22 °C air at 40% RH and 60 °C water at 300 kPa absolute. The fully wet case uses 27 °C air at 90% RH and 7 °C water at 420 kPa absolute.

| Result | Dry | Fully wet |
| --- | ---: | ---: |
| Heat to air (W) | 4424.246 | −4621.095 |
| Air film (W/(m²·K)) | 62.5680 | 64.0888 |
| Collar Reynolds number | 2621.355 | 2634.465 |
| Colburn factor | 0.0105251 | 0.0105560 |
| Surface friction factor | 0.0382612 | 0.0584448 |
| Core air friction (Pa) | 51.5086 | 78.1387 |
| Air acceleration (Pa) | 0.9406 | −0.3624 |
| Air core pressure drop (Pa) | 52.4492 | 77.7763 |
| Air outlet pressure (kPa absolute) | 101.27255 | 101.24722 |
| Condensate (kg/h) | 0 | 4.373981 |

An independent check summed CSV cell duties, condensate and drain enthalpy and reconstructed the stream balances from JSON inlet and outlet states. Energy residual magnitudes were 9.1 × 10⁻¹² W for the dry case and 7.4 × 10⁻⁶ W for the fully wet case. The wet moisture residual magnitude was 4.34e−19 kg/s. The face pressure equation reconstructed from exported absolute pressures, humid-air densities and flow areas agreed within 1e−7 Pa. The wet case rated 100% wet contact and 66.47% mean fin efficiency.

| Cells per leg | Dry heat to air (W) | Dry air loss (Pa) | Wet heat to air (W) | Wet air loss (Pa) | Condensate (kg/h) |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 4 | 4423.419949 | 52.44867610 | −4621.112292 | 77.77628599 | 4.373998669 |
| 8 | 4423.971079 | 52.44903201 | −4621.098097 | 77.77629200 | 4.373984673 |
| 16 | 4424.246094 | 52.44920960 | −4621.094518 | 77.77629352 | 4.373981145 |
| 32 | 4424.383476 | 52.44929832 | −4621.093627 | 77.77629389 | 4.373980267 |
| 64 | 4424.452085 | 52.44934262 | −4621.093404 | 77.77629399 | 4.373980046 |
| 128 | 4424.486407 | 52.44936479 | −4621.093348 | 77.77629401 | 4.373979992 |

On the last refinement, dry and wet duty changed by 0.000776% and 0.00000120%. Air pressure drop changed by less than 0.00004% in both cases.

## Dry herringbone-fin rating

Single rows are centered across the face, and only multirow staggered banks can select a diagonal throat.

The three examples below are illustrative and use a three-row, 24-leg staggered bank with 25.4 × 19.05 mm tube pitches, 9.76 mm collars, 2.54 mm fin pitch and 0.115 mm fin thickness. The projected half-wave and peak-to-valley depth are 4.7625 and 1.37 mm. All use inlet air at 101.325 kPa absolute. The R32 and R410A inlets are 2450 kPa absolute and 60 °C. Their absolute pressure and temperature stay within the complete condenser models.

| Case at 16 cells per leg | Duty to air (W) | Airside film (W/m²·K) | Air core static loss (Pa) | Tube fluid loss (kPa) | Outlet subcooling (K) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Hot water | 4967.368 | 69.548 | 26.137 | 116.257 | — |
| R32 | 5783.212 | 67.436 | 23.040 | 51.160 | 7.603 |
| R410A | 4115.853 | 105.913 | 109.697 | 15.638 | 9.609 |

Independent log-product calculations verified `j` and `f` at collar Reynolds numbers 1000 and 4000 and reconstructed them at the rating conditions. The checks independently reconstructed both external areas, the minimum open section, hydraulic diameter, equivalent fin efficiency and face pressure change. The nominal runs have energy residual magnitudes below 10⁻¹⁰ W and tube momentum residual magnitudes below 0.0015 Pa. Dry-air humidity ratio was conserved in all cases. The five-grid studies used 8, 16, 32, 64 and 128 cells per leg. From 64 to 128, duty changed by at most 0.00317%, air static loss by at most 0.000064 Pa and any refrigerant boundary by at most 2.37 mm.

With native CoolProp 8.0.0 for refrigerant and humid air, duty differs from the embedded properties and ideal air by 0.0054% for R32 and 0.0096% for R410A. Independent herringbone whole-coil measurements remain open. [Original regressions](https://doi.org/10.1016/S0017-9310(98)00288-9)

## Predicted partly wet plain-fin rating

The Runge–Kutta integrator checks the accepted weighted endpoint for a valid bulk-air state even when that endpoint finishes the contact interval. An inadmissible step is retried at smaller size. The partly wet solver couples the published heat Colburn factor and heat-to-mass ratio to the total wetted tube and fin area. It discards each trial mesh before evaluating another.

The illustrative project has four staggered rows of six 0.48 m legs, matching the collar and pitch family of samples 24–26 in the source. It uses embedded liquid water at 7 °C and 420 kPa absolute, and ideal moist air at 27 °C, 50% relative humidity and 101.325 kPa absolute. The mass flows are 0.108 kg/s water and 0.19 kg/s dry air. The test case is illustrative. Its particular circuit and inlet conditions are supplied inputs for numerical checks. [Project](../examples/wet-partly-predicted-airside.thermocoil.json) · [Original experiments](https://doi.org/10.1016/j.ijheatmasstransfer.2006.07.017)

At 16 cells per leg, the numerical result gives 2750.033 W of air cooling and 0.884730 kg/h of condensate. The water pressure loss is 66.0374 kPa. The converged total wet area is 91.0956% and the wet fin area is 90.5266%. The sensible film is 56.4805 W/(m²·K) and the mass film is 0.0730586 kg/(m²·s) per humidity-ratio difference. The whole-coil energy and momentum residual magnitudes are about `7.36 × 10⁻⁶ W` and `1.79 × 10⁻³ Pa`. The water mass balance closes at the recorded precision.

| Cells per leg | Cooling (W) | Water pressure loss (Pa) | Condensate (kg/h) | Total wet area (%) |
| ---: | ---: | ---: | ---: | ---: |
| 4 | 2750.037035 | 66037.427977 | 0.884736094 | 91.098662 |
| 8 | 2750.033524 | 66037.415986 | 0.884731087 | 91.096146 |
| 16 | 2750.032609 | 66037.413550 | 0.884729869 | 91.095581 |
| 32 | 2750.032396 | 66037.414625 | 0.884729555 | 91.095406 |
| 64 | 2750.032336 | 66037.414689 | 0.884729485 | 91.095377 |

From 32 to 64 cells per leg, cooling changed by `5.92 × 10⁻⁵ W`, condensate by `1.93 × 10⁻¹¹ kg/s` and total wet area by about 0.000029 percentage points. An independent scalar reconstruction used collapsed four-row regressions from the cited equations. It agreed with the reported heat and mass films within `1 × 10⁻¹⁰ W/(m²·K)` and `1 × 10⁻¹² kg/(m²·s)`. The bank area residual was `−3.44 × 10⁻⁸` after six evaluations. With native CoolProp 8.0.0 water, cooling increased by 0.01164 W, water pressure loss decreased by 1.353 Pa and wet area decreased by 0.00121 percentage points. The same geometry at 90% RH was rejected when the limiting trials gave fully wet contact.

Independent partly wet whole-coil measurements and a pressure-loss closure remain open.

Run the illustrative case and the mesh study:

```powershell
thermocoil rate examples/wet-partly-predicted-airside.thermocoil.json --json partly-wet.json
thermocoil mesh examples/wet-partly-predicted-airside.thermocoil.json --segments 4,8,16,32,64
```

## Parallel circuits and inlet air distribution

Dry iterates query midpoint thermal properties directly and apply full psychrometric and dry-surface checks to the accepted states.

The analytical network check uses three constant-property laminar water branches with lengths in the ratio 1:2:3, equal 8 mm bores, equal air and water inlet temperatures, and zero connector loss. Hagen–Poiseuille flow predicts a 6:3:2 split and a 52.08707 Pa drop at 0.016 kg/s total flow. The numerical split agrees within `5e−7 kg/s` per circuit and pressure within 0.01 Pa. An interlaced two-branch case maps a `3 × 3` inlet tile grid onto `7 × 8` air lanes and checks air and water enthalpy, total flow, water vapor and branch-order invariance. A uniform mapped single branch matches the original serial route within `1.62e−4 W` and `5.94e−3 Pa` with the network's tighter local pressure tolerance. Topology tests reject duplicate, missing and disconnected tube assignments.

The illustrative coil has two 12-leg circuits, 0.60 m legs, 8 mm tube ID, and 0.17 kg/s of 60 °C water at 300 kPa absolute. Circuit 2 has an additional inlet `K = 12`. The `2 × 2` face map varies dry-air mass flux, temperature and humidity, at a total dry-air flow of 0.24 kg/s and 101.325 kPa absolute. On the 384-cell mesh, the rating gives 4353.284 W of heating, 41.622 °C outlet air, and 49.75361 kPa of tube-side pressure loss. The two branches carry 0.09292654 and 0.07707346 kg/s and deliver 2027.604 and 2325.680 W respectively. Their outlet pressure spread is `1.4 × 10⁻⁵ Pa`.

Independent checks reconstructed both stream energy changes, the two branch pressure budgets and the mass balances from the JSON and 384 CSV rows. The energy residual magnitude was below `10⁻¹⁰ W`. The tube mass and air vapor residuals were zero to reported precision, and the dry-air flow residual magnitude was `5.0e−16 kg/s`. Local lane dry-air flows ranged from 1.03125 to 2.62500 g/s.

| Cells per leg | Heat to air (W) | Tube loss (kPa) | Circuit 1 flow (kg/s) |
| ---: | ---: | ---: | ---: |
| 4 | 4351.497619 | 49.75344972 | 0.092926481008 |
| 8 | 4352.688876 | 49.75355854 | 0.092926523024 |
| 16 | 4353.283568 | 49.75361126 | 0.092926543145 |
| 32 | 4353.580661 | 49.75363723 | 0.092926552933 |
| 64 | 4353.729148 | 49.75364998 | 0.092926558119 |
| 128 | 4353.803333 | 49.75365603 | 0.092926560221 |

On the last refinement, duty changed by 0.001704% and pressure loss by 0.00001216%. The outlet pressure spread stayed below `1.6 × 10⁻⁵ Pa` at every mesh. Independent coil measurements remain pending.

## Dry liquid microchannels with several passes

The multiport area sums the solid strips directly, and the hydraulic diameter follows from the ratio of port sides. An analytical test checks very thin walls.

The rectangular-port tests compare the published fits with the square-duct and parallel-plate limits. An independent Fourier-series solution for fully developed rectangular Stokes flow predicts the resistance of the illustrative aspect ratio at constant properties. Solving the analytical pass balances with the specified entry losses agrees with the calculated tube flows and total pressure loss within 0.1%. Other tests verify dry water and subcooled R134a operation, alternate pass traversal and header mixing, and rejection of invalid layouts, excessive storage, out-of-envelope flow and nonliquid R134a.

The two illustrative projects share a dry, bare 12-tube slab with seven tubes in pass 1 and five in pass 2, each 1.0 m long. Each tube has ten 1.09 × 0.80 mm ports, with a hydraulic diameter of 0.92275 mm. The entry K is 45 for tubes 2 and 9 and 2 elsewhere. Both cases use 0.14 kg/s of dry air at 22 °C, 40% relative humidity and 101.325 kPa absolute, with a prescribed air film of 30 W/(m²·K). Water enters at 60 °C and 300 kPa absolute at 0.011 kg/s. R134a enters at 33 °C and 1050 kPa absolute at 0.0045 kg/s. The examples use the embedded property providers. [Water project](../examples/dry-microchannel-multipass.thermocoil.json) · [Subcooled R134a project](../examples/dry-microchannel-r134a.thermocoil.json)

| Result at 16 cells per tube | Water | Subcooled R134a |
| --- | ---: | ---: |
| Heat to air (W) | 333.486257 | 53.334999 |
| Air outlet (°C) | 24.339454 | 22.374153 |
| Liquid outlet (°C) | 52.754049 | 24.755443 |
| Liquid pressure loss (kPa) | 7.82889336 | 1.00757755 |
| Pass 1 tube flow coefficient of variation (%) | 6.05732 | 6.34983 |
| Pass 2 tube flow coefficient of variation (%) | 8.53321 | 8.90092 |
| Highest local port Reynolds number | 485.763 | 518.800 |
| Energy residual magnitude (W) | 3.18 × 10⁻¹² | 2.37 × 10⁻¹² |
| Momentum residual magnitude (Pa) | 6.86 × 10⁻⁵ | 8.75 × 10⁻⁶ |

Independent checks reconstructed both whole-coil stream energy changes, each pass mass and mixed enthalpy, and the momentum budgets from 192 exported rows per case. Air humidity ratio stayed constant. The largest pass outlet pressure spread was less than 0.00004 Pa over both mesh studies.

| Cells per tube | Water duty (W) | Water loss (kPa) | R134a duty (W) | R134a loss (kPa) |
| ---: | ---: | ---: | ---: | ---: |
| 4 | 331.042452 | 7.82453931 | 53.434883 | 1.00765268 |
| 8 | 332.673138 | 7.82747641 | 53.244739 | 1.00750918 |
| 16 | 333.486257 | 7.82889336 | 53.334999 | 1.00757755 |
| 32 | 333.892245 | 7.82959530 | 53.567276 | 1.00790297 |
| 64 | 334.095093 | 7.82994127 | 53.681953 | 1.00806265 |
| 128 | 334.196480 | 7.83011323 | 53.738926 | 1.00814175 |

The last refinement changed water duty by 0.03035% and loss by 0.00220%. It changed R134a duty by 0.10613% and loss by 0.00785%. R134a duty was nonmonotonic on the coarsest grids. The results are analytical or illustrative. Independent flat-tube coil measurements remain pending.

## Dry louvered microchannel rating

The microchannel solver checks whole-coil momentum after mixing, in addition to its branch checks. It allows the accumulated cell absolute tolerance and the standard relative pressure tolerance.

The two illustrative calculations use 12 tubes in two passes with a projected 0.11365 m² face and the 20 mm louver geometry family. Air enters at 22 °C, 40% RH and 101.325 kPa absolute at 0.14 kg/s dry air. Water enters at 60 °C and 300 kPa absolute at 0.014 kg/s. The second case supplies subcooled R134a at 33 °C and 1050 kPa absolute at 0.0045 kg/s in the same geometry. The two face-loss coefficients are zero in both illustrative inputs. An analytical test also verifies nonzero supplied face coefficients. [Bundled water project](../examples/dry-louvered-microchannel.thermocoil.json) · [Original airside experiments](https://doi.org/10.1016/S0140-7007(01)00025-1)

| Case at 16 cells per tube | Duty (W) | Air core static loss (Pa) | Tube-fluid pressure loss (Pa) | Maximum pass pressure spread (Pa) |
| --- | ---: | ---: | ---: | ---: |
| Hot water | 1938.891 | 48.84885 | 10126.020 | 8.36 × 10⁻⁷ |
| Subcooled R134a | 70.85778 | 47.60952 | 742.214 | 8.57 × 10⁻⁸ |

Independent calculations reconstructed the gross and minimum openings, tube and fin areas, fin metal mass, Colburn and friction factors, fin efficiency and static pressure loss. At the shared 267.84 louver Reynolds number, both cases used a 108.501 W/(m²·K) film and 94.445% fin efficiency. Each cell independently balanced its assigned dry-air stream, including the half-width edge strips. Whole-coil energy residual magnitudes were below 1.0 × 10⁻¹² W and tube-side momentum residual magnitudes below 7.5 × 10⁻⁵ Pa. The colder humid-air test was rejected at the first cell for supersaturation.

At 4, 8, 16, 32, 64 and 128 cells per tube, both cases retained the liquid phase and converged in duty. The last refinement changed water duty by 0.8872 W (0.0459%) and air loss by 0.000589 Pa. The corresponding R134a changes were 0.0000115 W and less than 0.00000001 Pa. A four-cell-per-tube live CoolProp 8.0.0 water and humid-air run gave 1956.429 W and 48.827 Pa, with independent pressure closure.

Independent louvered whole-coil measurements and two-phase port validation remain open.

## Distributed liquid microchannel headers

With ideal headers, identical tubes share one accepted thermal march within each pass. Each tube still receives its own records at the correct physical positions.

An analytical two-tube isothermal test uses constant liquid properties, circular Hagen–Poiseuille friction, Bernoulli velocity changes, specified nonzero junction losses, and an independent rectangular Stokes series. Scalar bisection predicts the two tube flows from the competing paths to the discharge. The test checks absolute junction pressures, physical station order, rail mass conservation and pressure components. The production rectangular polynomial agrees with the exact-series whole-path pressure loss to within 0.1%. Further tests exercise invalid header bores, out-of-envelope speed, incompatible pass counts, and the full coupled flow balance.

The illustrative water case has 12 tubes, 6 mm supply and 8 mm collector bores, smooth rails, and zero added junction loss. Water enters at 60 °C, 300 kPa absolute and 0.022 kg/s. Air enters at 22 °C, 40% RH and 101.325 kPa absolute at 0.14 kg/s dry air. The 16-cell case converged in three balance iterations with branch flows from 1.684 to 2.204 g/s and candidate discharge pressure spread of `2.85 × 10⁻⁹ Pa`. Its outlet was 296.8229495 kPa absolute. The weighted rails contributed `57.220 Pa` of friction and `−132.406 Pa` of signed velocity change. The energy and whole-fluid momentum residuals were `1.82 × 10⁻¹² W` and `−1.75 × 10⁻⁵ Pa`. A separate scalar calculation reconstructed the rail loss components, absolute station pressures, mass and enthalpy balances, and weighted path losses. [Illustrative project](../examples/dry-microchannel-distributed-headers.thermocoil.json)

| Cells per tube | Duty (W) | Fluid static Δp (Pa) | Air static Δp (Pa) | Tube flow CV (%) |
| ---: | ---: | ---: | ---: | ---: |
| 4 | 2580.508 | 3188.452 | 49.27453 | 7.3235 |
| 8 | 2553.702 | 3183.802 | 49.25674 | 7.3171 |
| 16 | 2538.090 | 3177.050 | 49.24639 | 7.2632 |
| 32 | 2529.680 | 3172.604 | 49.24081 | 7.2250 |
| 64 | 2525.321 | 3170.118 | 49.23791 | 7.2026 |
| 128 | 2523.101 | 3168.811 | 49.23644 | 7.1908 |
| 256 | 2521.981 | 3168.142 | 49.23570 | 7.1847 |

The finest refinement changed duty by 0.044%, fluid static pressure change by 0.021%, and flow CV by 0.085% relative to the 128-cell calculation. The 16-cell illustrative duty was 0.64% above the 256-cell result. The same header model was exercised with a prescribed-film bare slab and subcooled R134a. At four cells per tube, evaluating both streams with native CoolProp 8.0.0 changed duty by +0.700 W, fluid static pressure change by +0.292 Pa, and air static pressure change by −0.033 Pa relative to the embedded providers. The illustrative checks exercise equations and model coupling. Independent header and whole-coil measurements remain open.

Run `cargo test -p thermocoil-solver --test microchannel_rating` for the analytical and illustrative tests. Run `thermocoil mesh examples/dry-microchannel-distributed-headers.thermocoil.json --segments 4,8,16,32,64,128,256` for the refinement study.

### Same-end distributed liquid headers

The same-end layout collects at the first tube. Its analytical two-tube test solves for the competing path losses by scalar bisection, using an independent rectangular Stokes series and circular Hagen–Poiseuille and Bernoulli terms with nonzero junction losses. The test checks the absolute station pressures, the direction of the collector span, mass conservation and the mass-weighted path losses. For both arrangements, the predicted tube flow agrees within 0.1 mg/s and the whole-path pressure loss within 0.1% of the exact duct-series reference. A regression test verifies that regenerating a pass preserves entry loss coefficients by physical tube position. [Discrete manifold layouts and pressure balance](https://doi.org/10.1016/j.applthermaleng.2015.06.069)

The illustrative same-end project uses the same 12 tubes, fluid and air inlet conditions, 6 mm supply bore and 8 mm collector bore as the opposite-end example. At 16 cells per tube, the same-end layout predicts 2.53942 kW duty, 3172.91 Pa fluid static loss, and tube flows of 1.745–2.118 g/s. Flow coefficient of variation was 5.984% with same-end collection and 7.263% with opposite-end collection for this particular geometry. The accepted same-end discharge was 296.827088 kPa absolute and the candidate discharge spread was 1.62 × 10⁻⁵ Pa. The rail components were 56.684 Pa of friction and −132.057 Pa of signed velocity change. [Illustrative input](../examples/dry-microchannel-same-end-headers.thermocoil.json)

| Cells per tube | Duty (W) | Fluid static Δp (Pa) | Air static Δp (Pa) | Tube flow CV (%) |
| ---: | ---: | ---: | ---: | ---: |
| 4 | 2581.894 | 3184.352 | 49.27545 | 6.0579 |
| 8 | 2555.055 | 3179.667 | 49.25764 | 6.0462 |
| 16 | 2539.420 | 3172.912 | 49.24727 | 5.9840 |
| 32 | 2531.000 | 3168.475 | 49.24168 | 5.9387 |
| 64 | 2526.635 | 3165.986 | 49.23879 | 5.9127 |
| 128 | 2524.412 | 3164.680 | 49.23731 | 5.8988 |
| 256 | 2523.291 | 3164.011 | 49.23657 | 5.8917 |

The last refinement changed duty by 0.044%, fluid pressure loss by 0.021% and flow CV by 0.121% relative to the 128-cell calculation. Independent reconstruction checks each rail span, absolute station and common-discharge pressures, mixed enthalpy, and the mass-weighted pressure components. The highest rail component difference in the seven-mesh same-end series was 1.07 × 10⁻¹³ Pa. Across those meshes, the energy residual was within 5.46 × 10⁻¹² W and the momentum residual within 3.13 × 10⁻⁵ Pa. Independent measurements of tube flow and header pressures remain open.

For the four-cell water case, native CoolProp 8.0.0 changed duty by +0.699 W, fluid static loss by +0.279 Pa, and air static loss by −0.033 Pa relative to the embedded providers. The bare water and louvered subcooled R134a variants also closed their energy and momentum balances.

```powershell
thermocoil rate examples/dry-microchannel-same-end-headers.thermocoil.json --json same-end-rating.json
python tools/verify-microchannel-headers.py same-end-rating.json
thermocoil mesh examples/dry-microchannel-same-end-headers.thermocoil.json --segments 4,8,16,32,64,128,256
```

## Saturated rectangular-port condensation diagnostic

The shared branch balancer validates every callback result before it computes a residual. Tests exercise nonfinite, nonpositive and unwritten entries, including an invalid derivative trial.

Five analytical states with constant endpoint properties verify the four Chisholm coefficient branches, both modified Weber formulas, both film regimes and high-Reynolds-number Fanning friction. An independent scalar calculation uses the vapor-side multiplier for the friction gradient and the original film equations. The largest relative difference between embedded and native CoolProp results across the 21 published comparison points was `2.61 × 10⁻⁷` for the observed quantities.

| Source and condition | Observable | Points | Mean signed error | Mean absolute percentage error | Signed error range |
| --- | --- | ---: | ---: | ---: | ---: |
| Martínez-Lara et al., Fig. 12, square 1.16 mm, 35 °C, G = 300, R32 | Friction gradient | 5 | +8.6% | 8.6% | +4.0% to +14.5% |
| Martínez-Lara et al., Fig. 12, square 1.16 mm, 35 °C, G = 300, R410A | Friction gradient | 5 | +7.2% | 7.3% | −0.3% to +23.2% |
| López-Belchí, Fig. 6.4, square 1.16 mm, 40 °C, G = 810, R32 | Film coefficient | 6 | +56.5% | 56.5% | +27.4% to +116.4% |
| Jige and Koyama, Fig. 7(b), 0.85 mm, 40 °C, G = 400, R410A | Nusselt number | 5 | +28.1% | 28.1% | +14.2% to +40.1% |

Mass flux `G` is in kg/(m²·s). The observations are approximate readings of isolated data-marker centers in the published plots. The CSV rounds quality to 0.001, friction gradient to 100 Pa/m, R32 film to 25 W/(m²·K) and Nusselt number to 1. These increments describe readings from the figures. The sources' reported uncertainty applies separately. The square ports use the reported 0.226 µm roughness, and the Jige specimen uses the reported 0.66/0.95 mm side ratio and nominal smoothness. In Fig. 7(b), quality is one minus the plotted liquid mass fraction. The R32 film uses 2478.91 kPa absolute from the thesis. The other pressures use nominal-saturation CoolProp 8.0.0 properties, with the mean bubble and dew pressure for R410A at each indicated temperature. The friction comparison approximates each published reduced gradient at its reported mean quality. Local pressure and quality histories are unavailable from the plots. [Observations](../examples/validation/port-condensation/observations.csv) · [Martínez-Lara et al.](https://doi.org/10.3390/en18185010) · [López-Belchí thesis](https://repositorio.upct.es/bitstreams/1a49b964-55da-4b90-8a30-b7bf14a71d37/download#page=135) · [Jige and Koyama](https://www.jstage.jst.go.jp/article/tjsrae/29/4/29_421/_pdf/-char/en#page=11)

The sampled friction errors are specific to the 1.16 mm geometry and one mass flux. A separate comparison uses reduced observations for a 0.78 mm R410A tube and a 0.82 mm R32 and R410A square-port tube. The larger film errors and the differences across specimens leave axial coil and phase-distribution qualification open. [Straight-friction comparison](#rectangular-port-straight-friction-candidate)

From the source workspace, run `python tools/verify-port-condensation.py <path-to-thermocoil.exe> --csv-out comparisons.csv`. Add `--coolprop <absolute-path-to-CoolProp.dll>` to replay the same input with the native backend. For a single illustrative point, run `thermocoil port-condensation --fluid r32 --pressure-pa-absolute 2450000 --vapor-mass-quality 0.62 --mass-flux-kg-m2s 300 --hydraulic-diameter-m 0.00085 --aspect-ratio 0.75 --roughness-m 0`.

### Rectangular-port straight-friction candidate

`port-condensation --compare-jige-friction` evaluates the 2016 Jige–Inoue–Koyama friction model alongside Kim–Mudawar with the same saturation properties. An analytical test checks the rectangular laminar and turbulent full-flow Fanning branches against a separately evaluated scalar equation. The campaign also has an analytical regression case in which optional film evaluation fails at the prescribed heat flux. The hydraulic outlets and the count of property lookups equal the hydraulic-only case. [Original friction correlation](https://doi.org/10.1016/j.ijrefrig.2016.03.020) · [Implemented equations](governing-equations.md#rectangular-port-straight-friction-candidate)

The [observation CSV](../examples/validation/port-condensation/friction-comparison-observations.csv) preserves 77 reduced experimental markers. For Huang et al., 54 markers were read from Fig. 6(b,c) at 35 and 40 °C. The 0.78 mm specimen had rectangular 0.66 × 0.95 mm ports per Table 2. The plotted quality is the inlet value. The paper's gradient reduction deducts contraction, expansion and momentum terms from the measured pressure difference. The 30 °C panel falls below the 2.0 MPa absolute diagnostic limit. [Huang et al., §§3.4 and 4.2](https://doi.org/10.3390/en17205105)

For the 2023 JSRAE report, 23 in-range markers were taken from the R32 circles and R410A diamonds in the square-port experiment at 40 °C and 400 kg/(m²·s). The liquid-quality abscissa was converted to vapor quality as `x = 1 − (1 − x)`. The CSV labels it as the plotted test quality because the figure gives no inlet or outlet designation. Hydraulic diameter was 0.82 mm. In both studies, gradients are rounded to 100 Pa/m and vapor mass qualities to 0.001. Absolute pressure was reconstructed from the nominal temperature using direct CoolProp 8.0.0 saturation calls, averaging bubble and dew temperatures for R410A. Zero roughness is a nominal input to the smooth-wall screen. [Original JSRAE report, §3.1.1.2 and Fig. 3.1.1.2-5](https://www.jsrae.or.jp/jsrae/committee/jisedai_R/Final_Report-e.pdf#page=105)

Signed bias is the mean of `100 × (prediction/observation − 1)`. MAPE is the mean of its absolute value. These percentages use the embedded saturation tables.

| Specimen and operating point | Markers | Kim–Mudawar bias / MAPE | Jige–Inoue–Koyama bias / MAPE |
| --- | ---: | ---: | ---: |
| Huang R410A, 35 °C, 200 kg/(m²·s) | 9 | −49.7% / 49.7% | −47.6% / 47.6% |
| Huang R410A, 35 °C, 250 kg/(m²·s) | 9 | −36.3% / 36.3% | −33.6% / 33.6% |
| Huang R410A, 35 °C, 300 kg/(m²·s) | 9 | −23.1% / 23.1% | −23.4% / 24.5% |
| Huang R410A, 40 °C, 200 kg/(m²·s) | 9 | −52.2% / 52.2% | −47.9% / 47.9% |
| Huang R410A, 40 °C, 250 kg/(m²·s) | 9 | −34.8% / 34.8% | −30.8% / 32.6% |
| Huang R410A, 40 °C, 300 kg/(m²·s) | 9 | −23.5% / 24.1% | −24.1% / 25.1% |
| JSRAE R32, 40 °C, 400 kg/(m²·s) | 14 | +8.4% / 8.4% | −8.0% / 9.6% |
| JSRAE R410A, 40 °C, 400 kg/(m²·s) | 9 | +18.5% / 18.5% | +11.4% / 11.4% |

The candidate improved the square-port R410A results and slightly worsened the square-port R32 absolute error. Both models substantially underpredicted the 0.78 mm low-mass-flux results. The figure comparison has no per-run absolute pressure or paired quality endpoints, and a local point prediction is compared with a reduced section gradient. The mixed errors support keeping the candidate as a point diagnostic. Qualification of an axial alternative and finned two-phase ratings still requires measured inlet and outlet states on the same run with known wall conditions.

```powershell
thermocoil port-condensation --fluid r410a --pressure-pa-absolute 2422123 --vapor-mass-quality 0.62 --mass-flux-kg-m2s 400 --hydraulic-diameter-m 0.00082 --aspect-ratio 1 --roughness-m 0 --compare-jige-friction
python tools/verify-port-condensation.py target/release/thermocoil.exe --friction-comparison --csv-out friction-comparison.csv
```

For a native replay add `--coolprop C:/path/to/CoolProp.dll` to the script invocation. The command example uses an illustrative local quality at the nominal square-port conditions. Across all 77 cases, the embedded and native candidate gradients differed by at most 0.000022%. The native result agreed with an independently evaluated scalar equation using direct HEOS properties within 4.4 × 10⁻¹¹ Pa/m.

The wall-film and 64-cell Matsumoto replays give R32 mean absolute film errors of 18.7% and 19.1% for Jige–Koyama.

### Wall-dependent rectangular-port film

Invalid geometry, mass quality and optional wall inputs are checked ahead of the property lookup. An analytical calculation independently checks the shear, capillary and liquid-slug terms, both liquid-slug branches and both auxiliary Fanning branches. Boundary tests exercise forward and inverse evaluation and out-of-range flux. Both fluids return 3 K through the command line's heat-flux input.

| Reference and operating condition | Evidence | Points | Kim–Mudawar MAPE | Jige–Koyama MAPE | Jige–Koyama signed error |
| --- | --- | ---: | ---: | ---: | ---: |
| Matsumoto et al., Fig. 9, R32, G = 200, 2 kW/m² internal heat flux | Measured film coefficient | 6 | 42.6% | 18.7% | −26.9% to +22.2% |
| Jige and Koyama, Fig. 8, R410A, G = 100, 3 K wall subcooling | Published calculated Nusselt curve | 4 | 38.9% | 5.6% | −7.8% to −3.8% |
| Jige and Koyama, Fig. 8, R410A, G = 400, 3 K wall subcooling | Published calculated Nusselt curve | 4 | 13.7% | 0.7% | −1.7% to −0.1% |

The six R32 points use isolated triangle centers from the lower panel of Fig. 9 at 40 °C and 2.48 MPa absolute. The section has a 1.02 mm hydraulic diameter and a nominal square cross section from Fig. 3. The comparison applies the nominal 2 kW/m² to the internal refrigerant-side area and uses mean section mass quality `x = 1 −` the plotted liquid mass fraction. The chart readings round film to 50 W/(m²·K) and quality to 0.001. Fig. 9 separately shows the experimental uncertainty. Jige–Koyama's calculated inner-wall subcooling was 0.232–0.445 K and the largest absolute heat-flux residual was 1.86 × 10⁻⁷ W/m². The local prediction uses a representative state for the 200 mm test section. [Matsumoto et al., Table 1 and Figs. 3 and 9](https://doi.org/10.11322/tjsrae.19-18_EM_OA)

The eight R410A points use the solid total curve in Fig. 8, rounded to the nearest Nusselt unit, at 40 °C, 0.85 mm, with the 0.66/0.95 side ratio and 2.422125 MPa absolute from the mean CoolProp 8.0.0 saturation pressure. The curve comparison tests equation reproduction. The measured Fig. 7(b) markers and the later JSRAE 0.82 mm data lack a reported per-point wall temperature or heat flux in their plots. Kim and Go's four-port-size campaign reports a nominal 3 kW/m² and is a candidate for a matched comparison once the full geometry, heat-flux area and point values are available. Across the replayed cases the largest relative native-to-embedded difference in the tabulated comparison observables was 3.55 × 10⁻⁷. The following numerical checks verify the axial balances. Matched multiport measurements remain open. [Jige and Koyama, Figs. 7 and 8](https://doi.org/10.11322/tjsrae.29.421) · [JSRAE final report, Fig. 3.1.1.2-3](https://www.jsrae.or.jp/jsrae/committee/jisedai_R/Final_Report-e.pdf#page=104) · [Kim and Go](https://doi.org/10.18462/iir.tptpr.2017.0047)

Run `python tools/verify-port-condensation.py <path-to-thermocoil.exe> --wall-film --csv-out wall-film.csv`. The source CSV records whether each reference is measured or calculated. With the same base inputs as the illustrative point above, add `--wall-subcooling-k 3`, then pass the returned `internal_heat_flux_w_m2` using `--internal-heat-flux-w-m2` in a second call. [Source CSV](../examples/validation/port-condensation/wall-film-observations.csv)

### Axial rectangular-port condensation

The shared property contract rejects endpoint pairs whose enthalpy or entropy difference is infinite. An analytical constant-property cell verifies the outlet quality, Kim–Mudawar friction and Zivi momentum against a scalar calculation. Another analytical case verifies static pressure recovery with positive friction. Guards cover invalid cell counts, pressures and saturation-domain exits.

Both illustrative mesh cases use 2450 kPa absolute at the inlet, mass quality 0.62, 300 kg/(m²·s), a 0.85 mm hydraulic diameter, 0.75 aspect ratio, 0.20 m length and 8000 W/m² internal heat flux. They each remove 5.553333 W per port. Seven meshes used 4, 8, 16, 32, 64, 128 and 256 cells. The absolute energy balance error stayed below 10⁻¹⁰ W and the integrated momentum residual stayed within 2.81 × 10⁻⁶ Pa. Selected embedded-table results are below.

| Cells | R32 pressure loss, Pa | R410A pressure loss, Pa | R32 Jige–Koyama effective film, W/(m²·K) | R410A Jige–Koyama effective film, W/(m²·K) |
| ---: | ---: | ---: | ---: | ---: |
| 4 | 3786.774716 | 2551.441269 | 7173.532680 | 3794.464950 |
| 16 | 3786.613825 | 2551.199185 | 7173.469197 | 3794.159234 |
| 64 | 3786.603764 | 2551.184041 | 7173.465224 | 3794.140087 |
| 256 | 3786.603135 | 2551.183097 | 7173.464975 | 3794.138890 |

An independent 512-step fourth-order Runge–Kutta calculation integrated `d(p + J)/dz = −F` and recovered pressure from the Zivi momentum flux with direct HEOS properties. The native 256-cell CLI agreed within 6.57 × 10⁻⁵ Pa in pressure loss and 6.34 × 10⁻¹² in outlet vapor mass quality. At 256 cells the embedded pressure losses were within 0.00032 Pa of the native results. Embedded outlet qualities were 0.514880754 for R32 and 0.461638706 for R410A. Condensation gave −127.725 Pa and −125.370 Pa of signed acceleration respectively. [Model equations](governing-equations.md#axial-rectangular-port-condensation)

The six Matsumoto R32 cases use the reported internal heat flux and 200 mm test length. The reconstruction adjusts inlet pressure and quality until the arithmetic mean of each inlet and outlet pair matches the nominal test pressure and plotted mean quality. Effective film uses the mean inferred wall subcooling. At 64 cells the Jige–Koyama mean absolute film error was **19.1%**, with signed errors from −29.1% to +22.2%. Kim–Mudawar's mean absolute error was **43.4%**. The selected plots supply film coefficients and mean vapor quality. The reconstructed pressure and quality endpoints are model outputs. A paired measured comparison remains open, particularly for R410A at known wall conditions. [Matsumoto et al., Figs. 3 and 9](https://doi.org/10.11322/tjsrae.19-18_EM_OA) · [Input readings](../examples/validation/port-condensation/wall-film-observations.csv)

Replay the R32 comparison with `python tools/verify-port-condensation.py <path-to-thermocoil.exe> --section-cells 64 --csv-out port-section-comparison.csv`. For the illustrative mesh case run

```powershell
thermocoil port-section --fluid r410a --pressure-pa-absolute 2450000 --vapor-mass-quality 0.62 --mass-flux-kg-m2s 300 --hydraulic-diameter-m 0.00085 --aspect-ratio 0.75 --roughness-m 0 --length-m 0.2 --internal-heat-flux-w-m2 8000 --cells 64 --wall-film
```

### Matched multiport campaign workflow

A section rejects an imposed heat so small that it rounds away in the inlet enthalpy. Checks also cover observations changed after solving, separately labeled heat-derived quality, an unsupported test retained in the report, and a valid hydraulic comparison when the alternate wall film is unavailable.

The included analytical campaign uses twelve equal-flow ports, 0.85 mm hydraulic diameter, a 0.75 aspect ratio, 300 kg/(m²·s), inlet pressure 2450 kPa absolute and inlet quality 0.62. It specifies 0.08 m at 6000 W/m² and 0.12 m at 9000 W/m² of internal heat flux. The specified removal for each specimen is 64.974 W. An independent fourth-order Runge–Kutta calculation with 512 steps per zone integrated the pressure-plus-momentum flux and the inner-wall temperature difference using direct CoolProp 8.0.0 properties and scalar inversion of the published wall-film equation. Doubling the reference mesh from 256 to 512 steps changed either outlet pressure by at most 1.08 × 10⁻⁸ Pa.

| Fluid | Reference outlet pressure, Pa absolute | Reference outlet vapor mass quality | Reference Jige–Koyama film, W/(m²·K) | Native pressure-loss error, Pa |
| --- | ---: | ---: | ---: | ---: |
| R32 | 2446178.481943 | 0.517514254 | 7182.947545 | +0.0002002 |
| R410A | 2447412.199652 | 0.465605035 | 3800.336077 | +0.0002964 |

The replay used 8, 16, 32, 64, 128 and 256 cells per zone. With native CoolProp at 64 cells per zone, the maximum absolute difference from the reference was 2.84 × 10⁻¹¹ in outlet quality and 5.20 × 10⁻⁴ W/(m²·K) in effective Jige–Koyama film. Embedded and native pressure losses differed by at most 3.23 × 10⁻⁴ Pa at that mesh. Across the embedded mesh study, the specimen energy residual was below 1.2 × 10⁻¹³ W and the momentum residual stayed below 4.1 × 10⁻⁶ Pa. [Analytical inputs](../examples/validation/port-condensation/analytical-multiport-campaign.json)

The Matsumoto R32 film observations constrain nominal flux, length and mean quality. Wu, Koyama and Kuwahara measured R410A with eight cooling subsections. The published specimen includes rectangular and rounded passages, begins with superheated vapor, and uses calculated local pressure and quality histories. Huang et al. publish reduced R410A pressure gradients, with per-run data available by request. A complete, in-envelope measured campaign with paired terminal states remains open. The Matsumoto replay gave 19.1% mean absolute Jige–Koyama film error. [Matsumoto et al.](https://doi.org/10.11322/tjsrae.19-18_EM_OA) · [Wu, Koyama and Kuwahara](https://www.tj.kyushu-u.ac.jp/en/igses/c_publication/public_pdf/2932.pdf) · [Huang et al.](https://doi.org/10.3390/en17205105)

### Paired axial friction comparison

`validate-port-sections --compare-jige-friction` advances two independent solutions through the same prescribed-flux zones. The candidate uses the published Jige–Inoue–Koyama straight-friction formula with the baseline's Zivi acceleration model. Each residual uses the same reported terminal pressure and vapor mass quality. Paired error statistics require an in-envelope observation and a prediction from both models. Regression tests cover a candidate-only geometry rejection, an out-of-envelope observation and a published Fanning-branch switch that straddles the pressure root without closing the momentum residual. [Jige et al. (2016)](https://doi.org/10.1016/j.ijrefrig.2016.03.020) · [Campaign schema](experimental-validation.md#matched-rectangular-multiport-tests)

The analytical replay covers the two-zone specimen above in both fluids at 300 kg/(m²·s), plus runs at 100 kg/(m²·s) with heat flux scaled in proportion to mass flux. The two mass fluxes exercise both liquid-only Fanning branches while keeping the prescribed enthalpy drop fixed. A scalar Python implementation uses direct CoolProp 8.0.0 saturation properties and fourth-order Runge–Kutta integration of pressure plus Zivi momentum flux. The reference uses 512 steps per zone. The CLI comparison uses 8, 16, 32, 64, 128 and 256 cells per zone with both saturation providers.

| Analytical case | Native reference outlet pressure, Pa absolute | Native reference outlet vapor mass quality |
| --- | ---: | ---: |
| R32, 300 kg/(m²·s) | 2446849.807206 | 0.517476589 |
| R410A, 300 kg/(m²·s) | 2447587.175530 | 0.465588308 |
| R32, 100 kg/(m²·s) | 2449556.372922 | 0.517324755 |
| R410A, 100 kg/(m²·s) | 2449657.678393 | 0.465390361 |

At 64 cells per zone the maximum absolute pressure and quality differences at all zone outlets were 2.48 × 10⁻⁴ Pa and 1.10 × 10⁻⁷ for the embedded tables. Native CoolProp gave 1.13 × 10⁻⁴ Pa and 1.08 × 10⁻¹¹. Across all replayed meshes, energy closed within 1.14 × 10⁻¹³ W and momentum within 2.76 × 10⁻⁶ Pa.

```powershell
thermocoil validate-port-sections examples/validation/port-condensation/analytical-multiport-campaign.json --compare-jige-friction --json paired-port-comparison.json
python tools/verify-port-axial-comparison.py target/release/thermocoil.exe --coolprop C:/path/to/CoolProp.dll
```

The bundled campaign's analytical observations use the Kim–Mudawar reference and serve as a solver regression. The independent replay above uses the Jige–Inoue–Koyama reference. Experimental comparison still requires per-run absolute pressure and vapor quality at both ends of the straight passage, specimen flow and geometry, and wall heat removal by zone. Huang et al. publish reduced gradients and list their underlying data as available by request. [Huang et al., Data Availability Statement](https://doi.org/10.3390/en17205105)

## Visualization and reports

Round tube and collar areas use factored annulus expressions. An analytical test verifies a pipe whose inner and outer diameters differ by one representable step. Output validation rejects destinations that alias the project or another requested export.

Independent checks read the XLSX packages and matched 1,539 typed segment rows to the existing CSV data. Cases included parallel circuits, both rectangular microchannel liquids, a condenser with split cells and a fully wet coil. The checks also reconstructed tube duty and inventory sums, length-weighted surface temperatures, and absolute outlet pressures. All five workbook snapshots restored their source projects. Excel opened the parallel-circuit workbook and recognized the worksheet tabs.

On Windows, the 3D view rendered round and rectangular tubes, responded to mouse orbit, applied an axial section, and linked a picked round tube to its 0.60 m temperature profile. An illustrative 70,597-tube geometry preview displayed 8,162 representative tubes and 96 of 237 fin planes. This was a geometry-only case. Analytical tests check physical tube centers, actual fin pitch, viewport bounds and picking.

## Design studies, manufacturing and cost

An analytical thin-annulus test confirms that the stable logarithm preserves the round wall resistance.

The round hot-water example varies straight length and circuit count. It screened 20 candidates, of which 15 met its limits. The selected cost-first design used four circuits and 0.45 m legs. It met the minimum duty of 3,400 W and maximum tube loss of 65 kPa after reevaluation at 64 cells per leg. Its estimated cost was 38.13791 USD using illustrative input rates. A separate calculation reproduced the stock, scrap and process costs and the fin and return counts of all 20 candidates. A bare-tube analytical cost derivative with respect to length agreed with the study's secant to within `1e−10 USD/m`.

The flat example varied the number of passes over 1–4 while preserving the individual tube entry coefficients. Three cases were feasible. The four-pass case failed the developed rectangular-port envelope. The lowest-pressure verified design had one pass and all 12 tubes assigned exactly once.

| Verified result at 64 cells per leg | Round hot water, case 4 | Flat-tube water, case 1 |
| --- | ---: | ---: |
| Heat to air (W) | 3500.074573 | 333.928996 |
| Tube pressure loss (Pa) | 1820.605122 | 1842.573453 |
| Energy residual magnitude (W) | 1.12 × 10⁻¹⁰ | 2.90 × 10⁻¹² |
| Momentum residual magnitude (Pa) | 1.86 × 10⁻⁴ | 1.60 × 10⁻⁵ |
| Verified candidates on the reported front | 10 | 3 |

An independent run rated both exported recommendation projects and reconstructed stream energy and branch mass balances. JSON resume reproduced the uninterrupted report. An automated interrupted Latin-hypercube study retained both completed rows and, after loading its checkpoint, matched the uninterrupted serial study. It also checked that all strata were sampled, that unavailable air pressure disqualified a case when constrained, and that an out-of-envelope design could not be recommended.

All reported examples are illustrative. [Study definitions](design-studies.md)

## Experimental validation and calibration

A test with adjacent floating-point densities checks the acceleration pressure of a dry cell. The serial dry-cell pressure convergence uses the same absolute tolerance as the parallel circuit cells.

The analytical campaign uses Hagen–Poiseuille friction and specified return losses, with two fit conditions and a third condition reserved for post-fit assessment. Its constant-property reference uses a return coefficient of 2.0 against the model baseline of 1.6. The full solver evaluates pressure-dependent water properties through all cells. The command line recovers a multiplier of 1.24993943 in 30 objective evaluations. An independent calculation reconstructed the three pressure references and the reported RMSE values.

| Analytical tube pressure residuals | Baseline RMSE (Pa) | Fitted RMSE (Pa) |
| --- | ---: | ---: |
| Two calibration conditions | 9.892397 | 0.001264 |
| One held-out condition | 7.238847 | 0.001790 |

Changing the independent observation did not change the fitted multiplier. Tests also check weighted and unweighted fitting, zero and missing values in the statistical summaries, and CSV/XLSX parity including project snapshots and source record IDs. The command line pairs both dry and fully wet airside assessments. Applying an identical film on the same collar geometry reproduced duty, and prescribed runs reported air pressure loss as unavailable. [Inputs and reference equations](experimental-validation.md)

## Published plain-fin coil campaign

The command line rates all seven dry airside points and all four wet reconstruction points from Saglia's published thesis. The dry Wang comparison spans collar Reynolds numbers from 871 to 2878. It predicts effective films of 31.94–53.82 W/(m²·K) against observed effective films of 24–71 W/(m²·K). [Campaign, observations and assumptions](saglia-2018-campaign.md)

| Comparison | Observations | Signed mean bias | RMSE | MAPE |
| --- | ---: | ---: | ---: | ---: |
| Dry effective external coefficient | 7 | −4.131 W/(m²·K) | 9.125 W/(m²·K) | 16.25% |
| Wet total heat to air, Lewis factor 0.5 | 4 | −272.4 W | 275.8 W | 17.51% |
| Wet sensible heat to air, Lewis factor 0.5 | 4 | −36.0 W | 46.5 W | 5.85% |
| Wet total heat to air, unity Lewis factor | 4 | −203.8 W | 205.1 W | 13.53% |
| Wet sensible heat to air, unity Lewis factor | 4 | −50.9 W | 56.6 W | 9.05% |

The wet reconstruction overpredicts cooling magnitude at both Lewis factors. The sourced non-unit factor moves the sensible result closer to the measurements and increases total-duty error. The calculation uses the circuit and pressure assumptions in the campaign and compares simulated air-stream duty with a reported reconciled total. It therefore quantifies model discrepancy for this reconstruction. Exact circuit information and matched per-quantity uncertainties remain open.

For the highest-humidity wet case, 8, 16, 32 and 64 cells per leg gave signed duties of −2460.155129, −2460.151917, −2460.151115 and −2460.150913 W. The 32-cell energy residual was `3.54 × 10⁻⁷ W`. Replacing the assumed water inlet pressure of 200 kPa absolute with 150 or 400 kPa changed the four modeled duties by at most 0.165 W. These are numerical sensitivity checks.

The public NIST COIL-W report documents a wavy-fin specimen. A comparison with it requires a wavy-fin model applicable to its geometry and test conditions. [NIST COIL-W report](https://tsapps.nist.gov/publication/get_pdf.cfm?pub_id=860897#page=103)

## Dry cross-counterflow circuitry and Taylor Coil C

The airside pressure solve forms the small pressure-driven volume change directly. The analytical two-cell test solves a pair of linear heat-duty equations for counterflow with fixed properties and checks both local duties to within `1e−6 W`.

The Taylor reconstruction uses the exact comparison window in the campaign record. The original Wang equations give a collar Reynolds number of 3600.01, Colburn factor 0.01045074 and core friction factor 0.03118096. An independent scalar calculation reproduced the geometry, film and pressure result. The reconstruction uses same-row hairpins, three per circuit (see [hairpin circuits](#hairpin-circuits)). Its circuits alternate two downstream hairpins and one upstream with one downstream and two upstream. They carry 0.131070 and 0.131018 kg/s, with outlet pressures within `5.4 × 10⁻⁴ Pa` after one balancing iteration. Whole-coil energy closure is within `10⁻⁷ W`. [Measurements and assumptions](taylor-2004-campaign.md)

| Quantity | Experimental reference | Prediction | Prediction minus measurement |
| --- | ---: | ---: | ---: |
| Heat to air (W) | 7367.333 | 8140.649 | +773.315 (+10.50%) |
| Air outlet (K) | 309.3204 | 310.4838 | +1.1634 |
| Water outlet (K) | 315.7352 | 315.4807 | −0.2544 |
| Air pressure loss (Pa) | 109.5991 | 67.7326 | −41.8665 (−38.20%) |

The specimen has rippled fin edges, which the model treats as flat.

The comparison is a single dry reconstruction. The duty at 4, 8, 16, 32, 64 and 128 cells per leg is 8137.473, 8139.290, 8140.196, 8140.649, 8140.875 and 8140.988 W. Moving from 64 to 128 cells changes the predicted core air pressure loss by `2.8 × 10⁻⁵ Pa`.

Illustrative sensitivity runs varied the assumed water inlet pressure from 150 to 400 kPa absolute and the assumed bore from 8.255 to 8.763 mm. The maximum changes in duty from the baseline were 0.043 and 12.547 W, respectively. A specified bend K of 1.5 increased modeled water pressure loss by 20.10 kPa and changed duty by 0.893 W. Reversing to coflow reduced duty by 230.41 W at identical geometry and inlet conditions. These changes quantify selected model inputs. The published coil bore, exact return routing, header losses, and pointwise standard uncertainty remain unspecified.

The ideal-air transport comparison sampled 0–60 °C in 1 K increments and 0–100% RH in 25 percentage point increments. Against CoolProp 8.0.0 `HAPropsSI`, the maximum differences at the 98 kPa absolute bound were 4.98% in viscosity and 3.70% in thermal conductivity, occurring toward the warm, humid end of the grid. Over the sampled 20–35 °C and 0–75% RH subset, they were 0.74% and 0.52%. This is a property-model comparison. [ASHRAE transport table](https://handbook.ashrae.org/handbooks/F25/SI/F25_Ch01/F25_Ch01_si.aspx) · [CoolProp methods](https://coolprop.org/fluid_properties/HumidAir.html)

## Dry fan and system operating point

When the cross-counterflow network records the flow split that has just converged during pressure balancing, the recorded thermal march starts from the accepted interface field and repeats the residual check.

The analytical pressure test solves `100 − 20 Q = 80 Q²` with the exact positive root `Q = 1 m³/s`. The integration checks verify pressure basis, density scaling, fixed-flow parity, cancellation, invalid curves and rejection outside the supported flow domain. The illustrative 384-cell project uses a fixed-speed tabulated curve at 1.20 kg/m³ with an external resistance of 600 Pa·s²/m⁶. [Illustrative inputs](../examples/dry-fan-system.thermocoil.json) · [AMCA methodology](https://www.amca.org/assets/resources/public/Standards%20for%20Member%20Download/amca-201-23.pdf)

| Illustrative 16-cell-per-leg result | Value |
| --- | ---: |
| Inlet airflow (m³/s) | 0.164461229 |
| Dry-air mass flow (kg/s) | 0.194641 |
| Fan total pressure rise (Pa) | 70.329691 |
| Coil core total pressure loss (Pa) | 54.219235 |
| Coil core static pressure loss (Pa) | 54.452 |
| External total pressure loss (Pa) | 16.110456 |
| Pressure residual (Pa) | `2.6 × 10⁻⁸` |
| Heat to air (W) | 4489.331629 |

An independent bisection at prescribed flows reconstructed total pressure directly from the inlet and outlet face velocity pressures. It found `0.164461229176 m³/s`, within `3.7 × 10⁻¹¹ m³/s` of the operating-point solver. Increasing the mesh from 64 to 128 cells per leg changed duty by 0.0358 W and airflow by `2.0 × 10⁻⁸ m³/s`. The illustrative resistance sweep at 0, 600 and 1200 Pa·s²/m⁶ resolved 0.181694, 0.164461 and 0.151895 m³/s. An illustrative fan curve applied to the six-circuit Taylor model also converged. Its result represents a modeled airflow scenario. Installed fan/coil measurements remain open.

## Complete dry condenser fan operating point

The search is described in [fan curves and condenser temperature checks](#fan-curves-and-condenser-temperature-checks). Analytical tests reject ascending endpoint crossings. One herringbone test checks that its fan flow bracket reproduces its 300–8000 collar Reynolds range. [Pressure basis](https://handbook.ashrae.org/Handbooks/S20/SI/S20_Ch21/S20_Ch21_si.aspx)

All six combinations of standard dry refrigerant and fin family converged on illustrative fan curves. The two bundled cases use 2450 kPa absolute and 60 °C refrigerant inlet, 101.325 kPa absolute inlet air, a fan reference density of 1.20 kg/m³ and an external resistance of 70 Pa·s²/m⁶. At 16 cells per leg each solves the dew, Shah regime and bubble boundaries with positive outlet subcooling. The fan curves and external resistance are analytical verification inputs. [R32 plain fin](../examples/dry-r32-condenser-fan.thermocoil.json) · [R410A herringbone](../examples/dry-r410a-herringbone-condenser-fan.thermocoil.json)

| Illustrative case | Inlet flow (m³/s) | Fan total rise (Pa) | Coil total loss (Pa) | External loss (Pa) | Duty (W) | Outlet subcooling (K) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| R32, plain fin | 0.50967746 | 34.3262 | 16.2745 | 18.0517 | 5785.445 | 7.569 |
| R410A, herringbone | 0.50805006 | 127.8433 | 109.9066 | 17.9366 | 4116.695 | 9.633 |

The pressure residual magnitude stays below 10⁻⁵ Pa for the two bundled cases. The analytical check recovered coil total pressure from the static pressures and independently calculated velocity pressure at each face. Independent bisection in fixed-flow mode agreed within 7.5 × 10⁻⁹ m³/s. Rerating at the resolved dry-air mass flow reproduced duty and core static loss exactly. Raising the illustrative external resistance from 55 to 85 Pa·s²/m⁶ reduced the R32 airflow from 0.520864 to 0.499334 m³/s and the R410A airflow from 0.512609 to 0.503630 m³/s.

The two five-grid studies used 8, 16, 32, 64 and 128 cells per leg. From 64 to 128, duty changed by at most 0.130 W and inlet flow by at most 6.7 × 10⁻⁸ m³/s. The solver rejects unsupported airside modes and low-flow or stratified condenser fan combinations.

Live CoolProp 8.0.0 also closed both featured fan balances with native refrigerant and humid air at four cells per leg. Independent installed condenser and fan measurements remain open.

## Fully wet fan and system operating point

Radial control-volume areas of a narrow annular fin use `ln_1p`, `exp_m1` and a factored annulus area difference. An analytical unit test verifies every control-volume weight for a radius difference of one representable step. The full nonlinear fin tests verify dry, partly wet and fully wet contact.

The illustrative fan example combines the four-row fully wet Wang coil with a piecewise-linear fan curve at 1.20 kg/m³ and an external resistance of 500 Pa·s²/m⁶. It searches from 0.170 to 0.260 m³/s within the supplied fan points. Each trial computes sensible and latent transfer, condensate drainage, and static and total coil pressure loss. Separate inlet and outlet velocity pressures are 4.152867 and 3.999655 Pa. The latter uses the outlet gas mass after condensate drainage. [Illustrative inputs](../examples/wet-fan-system.thermocoil.json) · [Wang et al.](https://doi.org/10.1115/1.2824075) · [AMCA pressure definitions](https://www.amca.org/assets/resources/public/Standards%20for%20Member%20Download/amca-201-23.pdf)

| Illustrative 384-cell result | Value |
| --- | ---: |
| Inlet volume flow (m³/s) | 0.195576056 |
| Dry-air mass flow (kg/s) | 0.222722825 |
| Fan total pressure rise (Pa) | 116.571280 |
| Coil static pressure loss (Pa) | 97.898967 |
| Coil total pressure loss (Pa) | 98.052179 |
| External total pressure loss (Pa) | 18.519067 |
| Pressure residual (Pa) | `3.4 × 10⁻⁵` |
| Heat to air (W) | −4919.850310 |
| Condensate (kg/h) | 4.652334 |

At the resolved mass flow the fixed-flow run reproduced duty and both stream pressure losses. The independent balance reconstructed condensate from dry-air mass and the humidity change. The energy residual magnitude was `8.2 × 10⁻⁶ W`, and the moisture balance closed within `10⁻¹⁸ kg/s`. The wet and dry fan tests also check flow bounds, fixed-flow parity and total-pressure accounting.

An independent bisection at prescribed flows computed the face velocity pressures from moist-gas mass and density. It resolved 0.1955760745 m³/s, within `1.9 × 10⁻⁸ m³/s` of the coupled solution. The illustrative mesh study at 4, 8, 16, 32 and 64 cells per leg gave cooling duties of 4919.872209, 4919.854699, 4919.850310, 4919.849220 and 4919.848946 W. Refining from 32 to 64 cells per leg changed duty by `2.7 × 10⁻⁴ W` and airflow by `6.5 × 10⁻¹¹ m³/s`.

Installed fan/coil measurements remain open.

## Native CoolProp and dry airside prediction

The adapter keeps each successfully opened library until the process exits, because unloading the Windows DLL on a test thread can stall. It resolves colocated runtime DLLs and retains the OS diagnostic on failure. Native humid-air flashes invert to temperature once before evaluating the remaining properties. A near-saturation retry uses the library's saturation humidity ratio to handle rounding at the vapor boundary. States farther outside that boundary return the original model error.

Windows verification used the standalone x64 CoolProp 8.0.0 build from JuliaBinaryWrappers, which builds from the upstream 8.0.0 source archive. The Windows package archive SHA-256 was `0aacaff4731ae59e26aed1dbf2cce6b63a65e80b5c5aa8ed2b2029ab815e14c2`. The runtime dependencies came from matching x64 MinGW packaging. CoolProp's published air state at 298.15 K, 101.325 kPa absolute and 50% RH gives 0.009925739 kg water/kg dry air and 50,423.4504 J/kg dry air. At those coordinates the live transport results were `1.835900 × 10⁻⁵ Pa·s` and `0.02623057 W/(m·K)`. The opt-in checks cover R134a saturation, liquid-water phase, humidity-ratio, dew-point and wet-bulb inputs, enthalpy inversion, the saturation boundary and error handling. [Upstream release](https://github.com/CoolProp/CoolProp/releases/tag/v8.0.0) · [Verified package](https://github.com/JuliaBinaryWrappers/CoolProp_jll.jl/releases/tag/CoolProp-v8.0.0%2B0) · [Build recipe](https://github.com/JuliaPackaging/Yggdrasil/blob/55a87e1beb408296610faa8eab7ad69755d9850c/C/CoolProp/build_tarballs.jl) · [Published property sample](https://coolprop.org/fluid_properties/HumidAir.html#sample-hapropssi-code)

The illustrative dry fan project with native humid air and the embedded water table uses 96 cells. To reproduce it, set `air.backend` to `cool_prop` and `setup.segments_per_leg` to 4 in a copy of the example. It converges at 0.164474829 m³/s with 4491.7178 W of heating, 54.46413 Pa of core static loss, and 54.23075 Pa of core total loss. The fan balance residual is `2.6 × 10⁻⁸ Pa`. An independent scalar calculation used the upstream Python wheel to reproduce the face states, collar Reynolds number, Prandtl number, and both pressure losses. The face enthalpies agreed within `4.37 × 10⁻¹¹ J/kg dry air`. Repeating the rating at the converged air mass flow reproduced duty and both stream pressure losses. [Illustrative fan inputs](../examples/dry-fan-system.thermocoil.json)

The coupled mesh study used 4, 8 and 16 cells per leg. Refining from 8 to 16 cells per leg changed duty by 0.287 W and airflow by `1.58 × 10⁻⁷ m³/s`.

CoolProp can return a phase flag with a quality just outside the saturation dome. The adapter then uses the physically adjacent saturated phase's limiting properties within CoolProp's `10⁻⁹` quality tolerance and retains the specified enthalpy or entropy. The illustrative native R134a condenser recovers all three boundaries. Its dew and bubble enthalpies agreed with separate upstream saturation flashes within `4.4 × 10⁻¹⁰ J/kg`. At four cells per leg, the condenser and the high-quality evaporator differ from their embedded-table counterparts by 0.0004 W and 0.0032 W in duty, respectively. Their energy residual magnitudes are below `10⁻¹⁰ W`. To reproduce those ratings, use `fluid.backend = cool_prop`, `air.backend = ideal_moist_air` and four cells per leg. [Condenser input](../examples/dry-r134a-condenser.thermocoil.json) · [Evaporator input](../examples/dry-r134a-evaporator.thermocoil.json) · [Upstream HEOS phase determination](https://github.com/CoolProp/CoolProp/blob/v8.0.0/src/Backends/Helmholtz/HelmholtzEOSMixtureBackend.cpp#L1838-L1856)

The command line reports Windows error 126 for a DLL missing its runtime dependencies.

## Parallel refrigerant circuits and extended applicability

All cases in this section are illustrative or analytical. None is compared with measured coil data.

**Applicability modes.** Every correlation check runs through one envelope. In published mode it returns an `Unsupported` message. In extended mode it records each excursion: the correlation, quantity, published range, and the evaluated minimum and maximum, with an evaluation count. The core unit test checks scaled reporting (SI comparison, mm/kPa/kW·m⁻² display) and the rejection of non-finite values in both modes. The following tests rate each case in both modes:

- Low-flow R32 and R410A condensers at 1.5× the example mass flow. The extended rating records the Shah (2022) low-flow mass-flux excursion and closes energy within 10⁻⁶ W. The published rating stops with the low-flow message.
- The R134a low-flow condenser. The extended rating records an all-liquid Froude excursion. The published rating stops at `Fr_LT`.
- Saturated R134a evaporation with a 1 W/(m²·K) air film. The extended rating records the internal heat-flux excursion and adds the unvalidated-estimate warning. The published rating stops at the heat-flux limit.
- The high-quality R134a evaporator with a 5 W/(m²·K) air film. The extended rating records the Wojtan two-phase wall heat-flux excursion and converges. Its dryout qualities are held at the nearest measured flux, and its inner film iteration uses the same rule. The published rating stops.

**Parallel circuits.** `crates/thermocoil-solver/tests/parallel_refrigerant.rs`:

| Case | Check | Result |
| --- | --- | --- |
| One generated circuit vs serial R410A condenser | Heat duty, pressure loss, outlet phase | Within 10⁻⁶ relative and 1 Pa |
| R134a, R32, R410A condensers, 2 and 3 circuits, per-circuit flow kept at the serial value | Branch flow sum, outlet pressure spread, branch duty sum, energy residual, boundary circuit indices, distributor warning | 10⁻¹² kg/s, < 0.1 Pa, 10⁻⁶ relative, < 10⁻³ relative |
| R134a high-quality evaporator, 2 circuits | Same balances; evaporated mass within total | Pass |
| Wet chilled-water coil, 2 circuits | Same balances; condensate equals dry-air mass × humidity change | Within 10⁻¹² kg/s |
| R32 and R410A full-path evaporators, two identical tubes as 2 circuits, dry and wet (native CoolProp, opt-in) | Each branch duty and superheat vs the single-tube rating; moisture residual | Within 10⁻⁴ relative and 0.01 K; < 10⁻¹² kg/s |
| R410A, 7.20 mm bore, 4249 kg/(m²·s) as one serial tube, generated as four circuits | Balance and extrapolation record; published mode | Balances close. The Shah (2009) inside diameter is listed, 7.2 mm against 8.0–8.8 mm published. Published mode rejects the case |

**Selector.** Unit tests cover the following. Two circuits halve the selector's mass flux, and the rating is ready without a serial-circuit fix. A 6.50 mm R134a bore selects the nearest Shah (2009) condenser in extended mode and raises the bore issue in published mode. The 7.20 mm R410A case is ready serially and with 4 circuits at 1062 kg/(m²·s) each.

## Calculated air film and volumetric airflow

All cases in this section are illustrative or analytical. None is compared with measured coil data.

**Channel film, analytical.** `airside::tests::analytical_plain_fin_channel_matches_an_independent_scalar_calculation` rates the illustrative inline bank: 3 rows × 8 tubes, 25.4 × 22 mm pitches, 9.52 mm OD, 0.6 m finned length, plain fins at 2.54 mm pitch and 0.12 mm thickness, and 0.6 kg/s of dry air at 22 °C. It restates the collar diameter, free-flow area, channel velocity, moist-air density, `Re_Dh`, `Pr`, `x*`, Stephan's `Nu` and the film from the project inputs. The model matches the face velocity within 10⁻¹² m/s, `Re_Dh` within 10⁻⁹ relative, and `Nu` and the film within 10⁻¹² relative. The channel is laminar and developing, with `Nu > 7.55`. At `x* = 10⁹`, `Nu` equals 7.55 within 10⁻⁶. At six times the airflow, the channel Reynolds number exceeds 2300. Published mode stops, and extended mode records the excursion.

**Selection and rating.** `crates/thermocoil-solver/tests/air_film_and_flow.rs`:

| Case | Check | Result |
| --- | --- | --- |
| Illustrative inline R134a condenser, automatic film, extended mode | Model chosen; rating's channel film vs selector film; every cell's air film; tube film positive; air pressure loss | `fin_channel`; within 10⁻⁹ relative; all equal; all positive; none reported |
| Same coil, published mode | Air film source | Entered film required |
| Inline bare-tube wet chilled-water coil | Air film source | Entered film required |
| Same coil with plain fins | Air film source; prescribed film; rating | Dry-surface estimate from `fin_channel`; equal to the estimate; rates with positive tube films |
| Illustrative water coil entered as `V̇ = ṁ_da v` | Derived dry-air mass; duty vs the mass-flow rating; 10 K warmer inlet at the same volume; negative volume | Within 10⁻¹⁴ kg/s; within 10⁻⁹ relative; less dry air; rejected |

In the condenser rating the channel film was 47.73 W/(m²·K): fin spacing 2.42 mm, `D_h` 4.84 mm, channel velocity 2.749 m/s, `Re_Dh` 868, `x*` 0.0221 and `Nu` 8.884. The selection unit test `illustrative_inline_bank_calculates_a_channel_film_unless_published_or_bare` checks the same rules on the water coil. In extended mode, the airside tests check that the Wang collar Reynolds and tube-pitch limits are recorded as excursions. In published mode they check that the original messages still stop the rating.

**CLI.** `thermocoil rate --duty fin-tube-condenser` on `examples/dry-r134a-condenser.thermocoil.json` with `air.volume_flow_m3_s = 0.5` derived 0.59175 kg/s of dry air. It selected the channel film: `Re_Dh` 856, `Nu` 8.866, 47.633 W/(m²·K). The rating gives 4.097 kW to air and 7.68 K outlet subcooling.
