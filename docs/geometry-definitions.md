# Geometry and units

The rectangular envelope is `[0, L] × [0, H] × [0, D]` in length, height and airflow depth. Where [tube rows have different lengths](#tube-rows-of-different-length), `L` is the farthest row end. Height and depth default to `N_y P_t` and `N_z P_l`. An optional measured fin-pack envelope centers the tube bank and sets its outside dimensions. Tube centers are checked against the pack edges. A staggered arrangement shifts successive rows alternately by one quarter pitch in opposite directions. Physical overlaps are checked using the closest center spacing.

A plate starts at the upstream axial end and repeats every `P_f`. Fin count includes only complete plates, `1 + floor((L − t_f)/P_f)` for a finned coil. FPI is `0.0254/P_f` and clear spacing is `P_f − t_f`. Fin volume and its two exposed broad faces subtract tube holes. The exposed tube cylindrical area subtracts the axial length occupied by fin plates. Derived area and mass exclude fin edges, bends, end plates and attachment hardware. Bare tubes are represented by the absence of a fin specification.

The core frontal area is `L H`. With prescribed film the free section at a tube center plane is `(L − N_f t_f)(H − N_y D_o)`. Rated staggered plain-fin banks use full-depth collars with diameter `D_c = D_o + 2t_f`. The fin hole radius and exposed cylinder use `D_c`, and fin mass includes collar metal between plates. The inner area, true tube wall conduction and tube mass retain the tube dimensions. With `P_d = hypot(P_l, P_t/2)`, the minimum free area is `(L − N_f t_f) [N_y min(P_t − D_c, 2(P_d − D_c)) + H − N_y P_t]`. The measured side allowance contributes to the clear width. Bypass and cross-lane redistribution remain open.

One staggered row is centered on its own. A diagonal throat requires two staggered rows.

The herringbone fin defines a projected half-wavelength `x_f` and a peak-to-valley sheet depth `p_d`. Its developed-area multiplier is `√(1 + (p_d/x_f)²)`. Apply it to the net sheet area and sheet metal volume after subtracting projected collar holes. Exposed collar area, collar mass and the frontal blockage use the same convention as for plain fins. The scene shows a representative fin sheet. [Developed area, Kim et al., Eq. 4](https://doi.org/10.1115/1.2824141)

Louvered round-tube fins define the height of the louver above the sheet and its pitch along the airflow (the major louver pitch), which must be below the longitudinal tube pitch. Slit (bridge) fins define the height of a raised strip above the sheet, which must be below the clear fin gap, the number of slits the air crosses over one longitudinal tube pitch, and optionally the width of a strip along the airflow. All strips of one tube row must fit into the longitudinal pitch. Strips side by side, for example on both sides of a bridge support, count once. Strips can also be raised on both sides of the sheet. The entered height is then that of one side, and the overall slit height is twice that. Area, mass and frontal blockage are those of the uncut sheet.

Physical tube legs are counted separately from the connectors between them. A circuit layout defines the hairpins, U-joints and Y-joints. Without one the coil is a single serial path whose connectors are only pressure losses. Rectangular multiport geometry derives flow and metal properties from the true port width and height, outer wall, web thickness and count. Fluid area is the sum of rectangular port areas. Wetted perimeter excludes metal webs except at their fluid interfaces.

Circuit passes reference each physical tube by its row and transverse position. `reverse_axial` means traversal from `x=L` to `x=0`. Consecutive passes in a branch share the same axial end for their connector. Hairpins join tubes 1–2, 3–4, … of one row at `x=L`, or at the end of their own row where rows have different lengths. The header end is `x=0`, where paths enter and leave and where U-joints and tees connect hairpins in any row. The [STEP export](project-format.md#step-geometry) draws return bends and Y-joints and lists those that run through each other. The real shape of a fitting comes from its supplier. Air face tiles span `[0,L] × [0,H]`, with `+X` along the tubes and `+Y` upward. The solver's air lanes are the intersections of one transverse tube pitch band and one axial segment span.

The microchannel slab has one row of `N` identical parallel flat tubes. Length `L` follows X, thickness `H_t` follows Y, and depth `W_t` follows the airflow direction Z. A centered port bank has port width `w` along Z, height `h` along Y, and uniform partition web thickness. The metal cross section sums the roof, floor, webs and end walls directly. The open flow area of each tube is `n_p w h`, and its port hydraulic diameter is `2wh/(w+h)`.

With transverse pitch `P_t`, the slab face area is `N P_t L` and its open area is `N(P_t − H_t)L`. Only the two broad faces contribute to the rated external area `2N W_t L`. Wall conduction uses projected roof and floor area `2 n_p w Δx` and thickness `(H_t − h)/2` in each cell. The internal heat-transfer area includes the entire wetted rectangular perimeter of every port. Reported inventory and metal mass cover straight tubes.

### Tube rows of different length

`geometry.row_lengths_m` gives each of the `N_z` tube rows its finned length `L_r`, measured along the row's own center line from the header end. The row carries `1 + floor((L_r − t_f)/P_f)` complete plates, and each counts with `1/N_z` of the net area and metal of a plate across all rows. The tube length, inside area, fluid volume, tube and collar metal and exposed cylinder of a row follow `L_r`. The totals of the coil are the sums over its rows. The frontal area `L H`, the fin count and the free area that the geometry reports are those along the farthest row end `L`.

A row at the radial offset `e` from mid-depth ends at `x` on the mid-depth line, where `x + e θ(x) = L_r` and `θ(x)` is the angle that the bends have turned up to there. On a flat coil `x = L_r`. Row ends within one fin pitch of each other, or within 1 mm without fins, count as one, at the last of them. The areas and masses still use the length of each row. In drawings, the fins of rows that end together reach halfway to the neighboring rows, or to the faces of the core. [Rating](physics-models.md#tube-rows-of-different-length)

### Inner-grooved tubes

`D_i` is the diameter at the groove root, `D_o − 2 t_w` with the bottom wall `t_w`. `n` fins of height `e` and apex angle `γ` run at the helix angle `β` to the tube axis. Each fin is a sharp triangle in the section normal to the fin, so its base on the tube cross-section is `b = 2 e tan(γ/2)/cos β`.

```text
A_flow = π D_i²/4 − n e b/2
P_wet  = π D_i + n [2 e/(cos(γ/2) cos β) − b]
D_h    = 4 A_flow/P_wet
```

The fins must fit around the bore at their tips. Real fins have rounded tips and roots, which the triangle omits. For the tube of NISTIR 6333 these equations give the published flow area (60.8 mm²), perimeter (44.6 mm) and hydraulic diameter (5.45 mm) within 2 %. Tube mass counts the fins.

### Dry louvered fin pack

A louvered microchannel slab has `N−1` intertube gaps and a face height `N H_t + (N−1)b`, with tube thickness `H_t` and gap `b = P_t − H_t`. The windward opening before fins is `(N−1) L b`. The effective number of folded legs follows the pitch density `n_f = (N−1)L/F_p`. A leg has developed length `s = hypot(b,F_p)`. Its projected blockage is `t(s−L_l) + L_l L_p sin θ`, with fin thickness `t`, louver cut length `L_l` and louver pitch `L_p`. Subtract the blockage of all legs from the opening.

The active tube area is the broad area bounding those gaps minus the fin attachment area, `A_p = 2D[(N−1)L−n_f t]`, where `D` is the depth along airflow. The fin area is `A_f = 2n_f [s(D+t) + L_l t(D/L_p−1)]`, including the modeled cut edges. Fin metal mass uses `n_f s D t ρ_fin`. The repeated-leg calculation represents a nominal folded strip and omits terminal half-pitch corrections, braze fillets and rounded tube edges. The geometry view locates the outer tube faces at the slab boundaries. [HoSung Lee, §5.9 and example 5.9.2](https://www.secilib.e-pustakalaya.com/UPLOADED/DIRPDF/pdf641.pdf#page=371)

The 3D viewer and report drawing use the same physical tube-center coordinates, on the developed core. For a bent coil, the 3D viewer then carries them along the plan path. Seen from above, the path leaves the `x=0` end and turns counterclockwise, as in the plan view. The report draws the tube-bank section through a straight face and, for a bent coil, the plan. The round scene uses the active outside envelope, including the collar diameter for predicted airside models. Fin centers are on their physical pitch grid at `x = i P_f + t_f/2`. Simplified visible fin sheets omit holes. Where tube rows have different lengths, each tube ends with its row, and a sheet covers only the rows that reach it. The louvered flat-tube scene shows tube footprints and the core envelope. The round wall area uses `π(D_o − D_i)(D_o + D_i)/4` to preserve the area of thin annuli.

### Distributed microchannel header geometry

The optional supply and collector each use a straight circular bore, with area `πD²/4` and one transverse pitch between consecutive junctions. Hydraulic station order follows tube position. The case represents a slab mounted with both headers horizontal at equal elevation. The first tube station defines the supply boundary, and the final station defines the collector boundary. Header dimensions affect the liquid hydraulics. Core dimensions, coil mass, calculated inventory and the displayed geometry continue to describe the slab itself. [Pressure convention and limits](physics-models.md#distributed-liquid-microchannel-headers)
