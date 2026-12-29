# Governing equations

For cell heat rate `q` positive from fluid to air, fluid flow `m_f` and dry-air flow `m_da`, the exit enthalpies are

```text
h_f,out  = h_f,in  − q / m_f
h_da,out = h_da,in + q / m_da
W_out = W_in
```

At the cell midpoint, the local tube-side coefficient is `h_i = Nu k_f / D_i`. For cell length `Δx`, the total resistance is

```text
UA⁻¹ = 1/(h_i A_i) + ln(D_o/D_i)/(2π k_t Δx) + 1/[h_o,eff (A_primary + η_fin A_fin)]
h_o,eff = 1/(1/h_o + R_fouling)
η_fin = tanh(m r φ)/(m r φ)
m² = 2 h_o,eff/(k_fin t_fin)
φ = (R_e/r − 1) [1 + 0.35 ln(R_e/r)]
```

Here `r` is half the tube outside diameter, plus the fin thickness where the airside model has full fin collars. `R_e` is the radius of the disc that Schmidt puts in place of the sheet around one tube:

```text
staggered bank of two or more rows:  R_e = 1.27 M √(L/M − 0.3),  M = P_t/2,  L = ½ √(P_l² + P_t²/4)
inline bank, or a single row:        R_e = 1.28 M √(L/M − 0.2),  M and L half the shorter and the longer pitch
```

With a measured fin pack, `R_e` is multiplied by the square root of the sheet area per tube over `P_t P_l`. [Source, range and accuracy](physics-models.md#plate-fin-efficiency)

The segment uses the both-unmixed crossflow effectiveness approximation. With `C=m cp`, `Cr=C_min/C_max`, and `NTU=UA/C_min`, it evaluates

```text
ε = 1 − exp[(NTU^0.22/Cr)(exp(−Cr NTU^0.78) − 1)]
q = ε C_min (T_f,in − T_air,in)
```

For `Cr=0`, use the continuous limit `ε=1−exp(−NTU)`. The implemented evaluation uses exponential minus one to preserve precision near zero.

The momentum model uses Darcy friction and signed single-phase acceleration, with `G=m_f/A_flow`.

```text
p_in − p_out = f_D (Δx / D_i) G²/(2 ρ_mid) + K G²/(2 ρ_in) + G²(1/ρ_out − 1/ρ_in)
```

The second term appears at the first cell of each leg after the initial leg. The pressure at the straight segment midpoint is measured after deducting the connector loss. Inventory sums `ρ_mid A_flow Δx` over the straight tubes.

Heat and pressure are iterated together with local pressure–enthalpy fluid flashes and constant-humidity air enthalpy inversion. The local convergence gate is `abs(residual) ≤ absolute + 1e−8 abs(iterate)`, with 1 µW for heat. For pressure the absolute part is 1 µPa per cell in dry single-phase ratings and 1 mPa per cell in the others. Outputs also pass whole-coil energy and pressure closure. The energy gate is the greater of 1 mW and 0.1% of the duty scale. The whole-coil momentum gate adds the segment absolute allowances and the relative pressure allowance.

## In-dome condensation

Shah Regime I uses midpoint saturation properties. With `x` the pure R134a vapor mass quality, `p_r = p/p_critical`, `Re_LT = GD/μ_l` and `Pr_l = c_p,l μ_l/k_l`, the implemented equations are

```text
Z = ((1−x)/x)^0.8 p_r^0.4
J_g = xG / sqrt(g D ρ_v (ρ_l−ρ_v))
J_g ≥ 0.98 (Z + 0.263)^−0.62
h_LT = 0.023 (k_l/D) Re_LT^0.8 Pr_l^0.4
n = 0.0058 + 0.557 p_r
h_i = h_LT [μ_l/(14 μ_v)]^n [(1−x)^0.8 + 3.8 x^0.76 (1−x)^0.04/p_r^0.38]
```

Use the same radial conductance network as the single-phase model. The cell temperature of the condensing side is the saturation temperature at midpoint absolute pressure. `C_air` is local dry-air mass flow times its midpoint heat capacity. The one-stream finite-capacity effectiveness is `1 − exp(−UA/C_air)`. Multiply by `C_air(T_sat,mid − T_air,in)` for the cell duty.

Base the all-liquid and all-vapor gradients `A` and `B` on total mass flux and the corresponding saturated phase density and Churchill Darcy factor. The two-phase friction contribution is `[ (A + 2(B−A)x)(1−x)^(1/3) + Bx³ ] Δx`. Use `v_mix=(1−x)/ρ_l+x/ρ_v` for the signed acceleration term `G²(v_out−v_in)`, prescribed bend loss and inventory. Compute the straight inlet pressure after the bend. The homogeneous model assumes equal phase velocities.

Damped iteration couples the thermal duty and momentum loss. At each pressure trial, bound the duty so the midpoint and outlet enthalpies stay between their local saturated endpoints. Reject a solution outside Regime I or a cell that reaches a phase boundary or reverses net condensation. The condensation cell divides absolute residual allowances of `1e−5 W` and `0.01 Pa` by the number of cells and adds the same `1e−8` relative allowance used in the dry solver. This holds the cumulative absolute allowance fixed when refining the mesh.

The representative tube surface divides the local midpoint bulk temperatures by the resistance network, with the air-side temperature rise toward the tube fluid scaled by `R_air UA`. It therefore lies between the two local midpoint temperatures.

## Inner-grooved tubes

`Re_lo = G D_h/μ_l`, `Pr_l`, reduced pressure `p_r`, mass quality `x` and specific volumes `v` are local. Both films use the wetted inside area. Condensation and two-phase friction are

```text
h D_h/k_l = 4.94 Re_lo^0.235 Pr_l^0.308 p_r^(−1.16x²) (−log₁₀ p_r)^(−0.887x²) [(v_v − v_l)/v]^(2.708x)
v         = x v_v + (1 − x) v_l
f_F       = 0.00506 Re_lo^−0.0951 K_f^0.1554,   K_f = 4 q″/(G D_h g) ≥ 650
−dp/dz    = 2 f_F v G²/D_h
```

Boiling uses the boiling number `Bo = q″/(G h_fg)`, the Bond number `Bd = g D_h (ρ_l − ρ_v) e/(σ n)`, the density ratio `R = ρ_l/ρ_v` and `C = [(1 − x)/x]^0.8 R^−0.5`:

```text
h D_h/k_l = 713.5 Re_lo^(0.53 − 0.64x²) Pr_l^(−0.23x²) p_r^(−5.80x + 7.46x²)
            Bo^(0.44 − 0.77x + 0.40x²) Bd^(0.56 − 0.11x) C^−0.068 R^(−4.70x + 6.22x²)
```

For R410A it is multiplied by `1 − 0.166 (ΔT_glide/T_sat)^[0.12x(1 − x)]`. [Models and limits](physics-models.md#inner-grooved-tubes)

## Moving phase and correlation boundaries

For a subcell occupying fraction `f` of the parent cell, multiply straight length, internal and external areas, inventory volume and dry-air mass flow by `f`. Divide the radial wall resistance by `f`. Each strip sees the parent air inlet. Recombine air streams using `h_mix = h_in + Σq_i/m_da` at unchanged humidity ratio. This is equivalent to mass-weighted enthalpy mixing.

Shah Regime II adds the gravity film term from Eq. (9) to Regime I. Its expression is `1.32 [g ρ_l(ρ_l−ρ_v)k_l³/(μ_l² Re_LS)]^(1/3)`, where `Re_LS=(1−x)Re_LT`. With `G ≥ 0.98 × 0.263^(−0.62) × √[g D ρ_v(ρ_l−ρ_v)]` the Regime I inequality holds at the dew point, and the solver brackets the one quality below which it fails at the local absolute pressure. Separate subcells lie on either side of that discontinuity.

With less flux the vapor is slow. The inequality is `x G/√[g D ρ_v(ρ_l−ρ_v)] ≥ 0.98 (Z + 0.263)^(−0.62)`. `x (Z + 0.263)^0.62` has one maximum along the tube, where `0.496 Z = (1 − x)(Z + 0.263)`. If the inequality holds there, it holds between one crossing above that quality and one below it. If not, both crossings are set to that quality, and the whole path is in Regime II. So every such path has two crossings, and none appears or vanishes as the flow changes. A cell keeps the crossings of its inlet pressure. At qualities of 0.99 and more Regime II has no gravity term. In a span on both sides of 0.99 the film resistances of the two parts add, weighted by their share of its heat.

The lowest flux follows from `x G/√[g D ρ_v(ρ_l−ρ_v)] > 0.95/(1.254 + 2.27 Z^1.249)` at all qualities of 0.01–0.99. `x (1.254 + 2.27 Z^1.249)` is concave in `x`, so one end of that range decides. In a trial split of parallel paths, a path with less flux keeps the films above, without Regime III. A settled split with such a path is refused. [Shah (2022), Eqs. (19) and (20)](https://doi.org/10.3390/inventions7040114)

Each potential endpoint has a pressure-dependent terminal enthalpy. The dew and bubble endpoints use saturated vapor and liquid enthalpy. The regime endpoint uses the quality satisfying the Shah criterion, with slow vapor at the inlet pressure of the cell. The solver bounds nonlinear duty trials by those enthalpies, updating the signed friction and acceleration residuals together. A putative crossing is re-solved by length bisection within the nominal cell. The crossover duty residual must be within 5 µW and the endpoint enthalpy is the local terminal enthalpy. The remaining length starts from the endpoint in the next zone.

The prescribed bend losses are solved isenthalpically with `Δp_b = K G²v_in/2 + G²(v_out−v_in)`. The zone after the bend follows from the enthalpy and the new pressure. [Shah (2009)](https://www.mmshah.org/publications/condensation%20corr%2009.pdf)

For pseudo-pure R410A, the saturation temperature is `T(h,p) = T_b(p) + [T_d(p)−T_b(p)] (h−h_l)/(h_v−h_l)`. At the span midpoint pressure this gives effective `c_glide = (h_v−h_l)/(T_d−T_b)`. The crossflow calculation uses `C_ref = m_f c_glide` and the inlet temperature of this line, reconstructed as `T_mid + q/(2 C_ref)`. The phase endpoints still use local absolute pressure. Pure fluids use the zero-glide limit with infinite refrigerant thermal capacity during condensation. [Lemmon (2003)](https://doi.org/10.1023/A:1025048800563) · [CoolProp 8.0.0 P–quality interpolation](https://github.com/CoolProp/CoolProp/blob/v8.0.0/src/Backends/Helmholtz/FlashRoutines.cpp#L1185-L1200)

## Small-tube low-flow condensation

The low-flow R134a mode uses `Fr_LT = (G/ρ_l)²/(gD)` at each pressure iterate. For `Fr_LT ≤ 0.026`, its regime boundary is `h(p,x=0.99) = h_l(p) + 0.99[h_v(p)−h_l(p)]`. With `h_LT = 0.023 Re_LT^0.8 Pr_l^0.4 k_l/D` and `r_μ = μ_v/μ_l`, the small-tube Regime I film is `h_LT [1 + 1.128 x^0.817 (ρ_l/ρ_v)^0.3685 r_μ^−0.2363 (1−r_μ)^2.144 Pr_l^−0.1]`. Regime II adds the same gravity term given above. Regime I therefore supplies a finite film at saturated vapor, while the gravity term is evaluated only on the lower-quality side of the resolved boundary. [Shah (2022), Eqs. (7), (8), (10), (12), (13), (19) and (20)](https://doi.org/10.3390/inventions7040114)

## Horizontal stratified condensation

Set `A = G/[gDρ_v(ρ_l−ρ_v)]^0.5` and `Z = (1/x−1)^0.8 p_r^0.4`. In the stratified section, `Fr_LT > 0.026` and Shah's Eq. (20) assigns Regime III where `Ax(1.254 + 2.27 Z^1.249) ≤ 0.95`. The remaining supported states use Regime II. The equation can be evaluated as `A[1.254x + 2.27 p_r^0.4996 x^0.0008(1−x)^0.9992] = 0.95`. The left side is concave on the quality interval. When it is below 0.95 at the lower endpoint and above 0.95 at the upper endpoint, the bracket has one crossing. The solver finds that quality at the trial pressure and forms its boundary enthalpy with the saturation lever rule.

The application excludes the Regime I criterion ahead of the crossing search. Subadditivity for the 0.62 power and weighted arithmetic–geometric mean bound `Ax(Z+0.263)^0.62` from above by `A[0.504 p_r^0.248 + 0.263^0.62]`. The implemented envelope requires this bound below 0.98. Regime II then uses the shear film of Eq. (11) plus the gravity film of Eq. (10). Regime III retains Eq. (10) alone. [Shah (2022), §3.3](https://doi.org/10.3390/inventions7040114)

## Saturated boiling

Let `Q > 0` be heat absorbed by the refrigerant and `q'' = Q/A_i`. The solver evaluates Shah (2022) with saturation properties at the midpoint of the straight cell. The inner diameter is both the hydraulic diameter and the heated-perimeter diameter.

```text
Re_LS = G(1−x)D_i/μ_l
Pr_l  = c_p,l μ_l/k_l
Bo    = q''/(G h_lg)
Co    = ((1−x)/x)^0.8 sqrt(ρ_v/ρ_l)
Fr_LT = G²/(ρ_l² g D_i)
We_GT = G²D_i/(ρ_v σ)
J     = Co × 0.38 Fr_LT^−0.3 when Fr_LT < 0.04, else Co
F_st  = 1 when Fr_LT < 0.04, else max(1, 2.1 − 0.008 We_GT − 110 Bo)
σ     = 0.05801 (1 − T_sat/374.21 K)^1.241 N/m
ψ_0   = 1 + 560 Bo^0.65
ψ_cb  = 2/J^0.8
ψ_bs  = ψ_0 (1 + 0.16/J^0.87)
h_i   = F_st max(ψ_0, ψ_cb, ψ_bs) × 0.023 Re_LS^0.8 Pr_l^0.4 k_l/D_i
```

The thermal residual compares `Q` with `C_air(T_air,in − T_sat,mid)(1 − exp(−UA/C_air))`, with air heat capacity frozen at the local inlet. Air outlet enthalpy decreases by `Q/m_da` and refrigerant enthalpy increases by `Q/m_f`. The same pressure gradients and signed homogeneous acceleration as in saturated condensation apply. Deduct the specified upstream bend loss before computing the straight-cell midpoint pressure. Check the isenthalpic bend endpoint separately against the quality envelope.

The coupled iteration constrains midpoint and outlet enthalpies using the supported qualities at their trial pressures. The heat and momentum residuals use total absolute allowances of `1e−5 W` and `0.01 Pa` divided over the nominal cells, with a relative allowance of `1e−8`. Output duty is `−Q` on the heat-to-air basis. [Shah (2022)](https://doi.org/10.1016/j.ijrefrig.2022.02.019) · [Mulero et al. (2012)](https://doi.org/10.1063/1.4768782)

For R32 and nominal R410A, the sensible dry equation uses the midpoint temperature interpolated between the bubble and dew endpoints at local pressure. Surface tension uses the corresponding refrigerant coefficients from the [CoolProp phase-property sources](https://github.com/CoolProp/CoolProp/tree/v8.0.0/dev/fluids). With dehumidification enabled, the contact solver supplies the outlet dry-air-basis enthalpy and humidity ratio and the integrated liquid drain enthalpy. The thermal residual becomes `Q + m_da(h_air,out − h_air,in) + Q_drain`. The moisture residual compares the decrease in dry-air-basis vapor flow to collected water. The same enthalpy, pressure and quality bounds apply to the refrigerant iteration.

## High-quality dry evaporator

The R32 and R410A full path applies the same cell conservation equations to subcooled liquid and to vapor and uses the matching saturation enthalpy to locate each phase boundary. It uses the Shah film along saturated spans before the Wojtan inception quality. After inception it uses the original partial-dryout interpolation between the Shah coefficient evaluated at inception and the mist-film coefficient at completion. If the computed completion quality exceeds one, the saturated model terminates at the dew point. Each split piece uses proportional internal area, external conductance and air flow. With wet contact, mixture air humidity ratio is obtained from the sum of each strip’s outlet water-vapor flow divided by the total dry-air flow. Heat transferred to the refrigerant and liquid drain enthalpy sum to the heat removed from air.

The Wojtan model uses the saturated density, transport, latent enthalpy and surface tension at midpoint pressure. Let `G` be total mass flux, `D` inside diameter and `q''` heat absorbed by the refrigerant divided by the entire inside area. Compute the dryout map as

```text
We_v = G² D/(ρ_v σ)
Fr_v = G²/[g D ρ_v (ρ_l−ρ_v)]
q_crit = 0.131 sqrt(ρ_v) h_lg [g σ (ρ_l−ρ_v)]^0.25
x_di = 0.58 exp[0.52 − 0.235 We_v^0.17 Fr_v^0.37 (ρ_v/ρ_l)^0.25 (q''/q_crit)^0.70]
x_de = min(0.999, 0.61 exp[0.57 − 0.0058 We_v^0.38 Fr_v^0.15 (ρ_v/ρ_l)^−0.09 (q''/q_crit)^0.27])
```

The annular film uses liquid film thickness `δ = D(1−sqrt(ε))/2` with the horizontal Rouhani–Axelsson void fraction `ε`. The convective contribution uses `Re_f = 4G(1−x)δ/[μ_l(1−ε)]` and `h_cb = 0.0133 Re_f^0.69 Pr_l^0.4 k_l/δ`. Combine it in cubic norm with the suppressed Cooper nucleate term `0.8 h_Cooper`, using the published 1 µm surface parameter. The equilibrium mist coefficient is `0.0117 Re_H^0.79 Pr_v^1.06 Y^−1.83 k_v/D`, with `Re_H = GD[x+(1−x)ρ_v/ρ_l]/μ_v` and `Y = 1−0.1[(ρ_l/ρ_v−1)(1−x)]^0.4`. Interpolate linearly in quality between annular `h(x_di)` and mist `h(x_de)` across partial dryout.

The saturated energy balance uses the finite air-side heat capacity at local inlet and saturation temperature at the straight-span midpoint. At each pressure iterate, a bracketed scalar heat solve updates the wall heat flux and dryout film. When the duty would reach saturated vapor, constrain the outlet to `h_g(p_out)` and bisect the piece length until the thermal residual is at most 5 µW. The saturated and superheated pieces see proportional air mass and area, with parallel air-strip enthalpy mixing. The latter uses the both-unmixed effectiveness relation and local vapor transport. The momentum residual includes friction, minor losses and signed homogeneous acceleration with the same straight-span pressure convention as condensation. [Wojtan et al., Part I](https://doi.org/10.1016/j.ijheatmasstransfer.2004.12.012) · [Part II](https://doi.org/10.1016/j.ijheatmasstransfer.2004.12.013)

## Wet chilled-water air contact

Let `u` be fractional equivalent external area within one cell and `T_c` the local coolant midpoint temperature. Use dry-air mass flow `m_da`, air film conductance `H_o = h_o A_o` and interface-to-coolant resistance `R_i = 1/(h_i A_i) + R_wall + R_fouling/A_o`. For the dry portion, `UA = 1/(1/H_o + R_i)` and `T_a(u) = T_c + (T_a,in − T_c) exp[−UA u/(m_da c_p)]`. The dry interface temperature is `T_s = T_c + UA R_i(T_a − T_c)`. Locate onset analytically where `T_s = T_dew(W_in,p_a)`. The wet portion follows the local balance

```text
J = (H_o/c_p) max[W − W_sat(T_s,p_a), 0]
Q_s = H_o(T_a − T_s)
(T_s − T_c)/R_i = Q_s + J[h_v(T_s) − h_l(T_s)]
dW/du = −J/m_da
dh/du = −[Q_s + J h_v(T_s)]/m_da
dH_drain/du = J h_l(T_s)
```

Here `J` and `Q_s` are local rates based on the full cell area and applied over `du`. The ideal humid-air vapor enthalpy and the liquid approximation `h_l = 4186(T_s − 273.15 K)` use a common water reference at 0 °C. The signed sensible air duty is minus the integral of `Q_s` and the latent air duty is the remaining moist-air enthalpy change. The coolant gains `m_da(h_in − h_out) − H_drain`. Outlet mixing uses dry-air-weighted `h` and `W`, with the summed drain flow equal to the loss of vapor from the air.

The wet interface temperature is bracketed between the dry resistance-divider temperature and the bulk air temperature. Adaptive RK4 step doubling advances the air state, drain energy, sensible duty and area-integrated surface temperature. The cell couples the calculated heat gain to coolant enthalpy and the single-phase pressure solution. Reported `UA` retains the dry resistance definition. [ASHRAE Mass Transfer](https://handbook.ashrae.org/handbooks/F21/SI/F21_Ch06/F21_Ch06_si.aspx) · [ASHRAE Dehumidifying Coils](https://handbook.ashrae.org/Handbooks/S24/SI/S24_Ch23/S24_ch23_si.aspx)

## Wet plain plate-fin conduction

For transverse and longitudinal pitches `P_t` and `P_l`, the circular model uses `r_o = sqrt(P_t P_l/π)` and a base radius `r_i` of `D_o/2`, or `D_o/2 + t_f` where the fins have full-depth collars. Its two exposed annular faces preserve the original plate-fin area per tube. The tube wall is at the common fin base temperature. Let `q_net` be heat flux entering the metal at radial position `r`.

```text
j(r)     = (h_o/c_p) max[W − W_sat(T(r),p_a), 0]
q_s(r)   = h_o[T_a − T(r)]
q_net(r) = q_s(r) + j(r)[h_v(T(r)) − h_l(T(r))]
d/dr[k_f t_f r dT/dr] + 2r q_net(r) = 0
dT/dr(r_o) = 0
```

At the base, the tube-side heat gain equals the exposed tube heat plus radial fin conduction. The numerical ring system solves this condition together with the fin temperature field. Conductance between radial nodes is `2π k_f t_f/ln(r_{i+1}/r_i)` per fin, and the source over each ring uses its two exposed faces. When the saturation margin changes sign, reconstruct the limiting radius in the local logarithmic radial coordinate. The wet-area fraction is the squared-radius fraction. Fin efficiency uses net heat transferred to the coolant, normalized by isothermal-fin heat at the local base temperature and integrated along the air contact. [Pirompugd, Wang and Wongwises](https://doi.org/10.1016/j.ijheatmasstransfer.2006.07.017) · [ASHRAE Mass Transfer](https://handbook.ashrae.org/handbooks/F21/SI/F21_Ch06/F21_Ch06_si.aspx)

## Predicted airside film and core momentum

Use the full-collar diameter `D_c` for the minimum open section, external areas and the fin base radius. `G_in = m_da(1 + W_in)/A_min`, `Re_Dc = G_in D_c/μ`, `c_p = c_p,da/(1 + W_in)`, `Pr = c_p μ/k` and `D_h = 4 A_min L_air/A_o`. Wang's regime-specific `j` and `f` yield `h_o = j G_in c_p Pr^(−2/3)`. The `f` definition uses external surface area. [Dry correlation](https://doi.org/10.1016/S0017-9310(99)00333-6) · [Wet correlation](https://doi.org/10.1115/1.2824075)

With `v = v_da/(1 + W)`, `σ = A_min/A_face` and `G_m = m_da[1 + (W_in + W_out)/2]/A_min`, the Kays and London face-pressure equation with zero added face-loss coefficients is

```text
Δp_f   = (G_m²/2) f (A_o/A_min) (v_in + v_out)/2
Δp_acc = (G_m²/2) (1 + σ²) (v_out − v_in)
p_out  = p_in − Δp_f − Δp_acc
```

Specific volume `v_out` updates with the solved absolute outlet pressure at the mixed air enthalpy and humidity. Ideal air uses `v_out − v_ref = v_ref Δp/(p_in − Δp)` for the pressure-driven change. Native humid air uses a flash at `p_out`, the mixed enthalpy and the mixed humidity ratio. The mean mass flux approximates the change in gas mass when liquid drains. `Δp_acc` is signed and can be negative for cooling. Thermal marching uses one absolute air pressure and the pressure equation is solved once after mixing. [Kays and London equation reproduced in Wang et al., Eq. 25](https://doi.org/10.1115/1.2824075)

### Dry herringbone-fin prediction

Compute `tan θ = p_d/x_f` and form `A_o = A_t + A_fin,projected √(1 + tan² θ)` using both sheet faces and excluding the projected collar-hole area. Use this developed external area in `D_h`, `A_o/A_t` and the face-pressure equation. The fin efficiency takes the sheet unfolded along the airflow, with the longitudinal pitch `P_l √(1 + tan² θ)`. The dimensionless fits are

```text
j = 0.324 Re^J1 (Fp/Pl)^J2 (tan θ)^J3 (Pl/Pt)^J4 N^0.428
f = 0.01915 Re^F1 (tan θ)^F2 (Fp/Pl)^F3 [ln(Ao/At)]^(-5.35)
    (Dh/Dc)^1.3796 N^(-0.0916)
```

The exponents follow the source regressions. The reduced friction factor includes lumped core entry and exit effects, so the core pressure calculation uses no additional contraction or expansion loss coefficients. [Developed sheet area](https://doi.org/10.1115/1.2824141) · [Original regressions](https://doi.org/10.1016/S0017-9310(98)00288-9) · [Author’s restatement](https://doi.org/10.1016/S0140-7007(01)00049-4)

### Partly wet bank closure

For a trial total wet-area fraction `a`, the Pirompugd regressions give `j_h(a)` and `R(a)`. Compute `h_o = j_h G_in c_p Pr^(−2/3)` and `k_m = h_o/(c_p R)` at the inlet moist-air state. The local wet vapor flux on the tube and annular fin is `j = k_m max[W − W_sat(T,p_a), 0]`. The surface balance uses independent sensible and vapor fluxes and the same local liquid drainage enthalpy. Weight the integrated wet tube and fin areas by their exposed areas to compute the bank wet fraction `a_calc`. A bracketed solve enforces `|a_calc − a| ≤ 10⁻⁶` inside the model bounds. Airside pressure stays at the inlet thermal reference throughout. [Pirompugd et al., Eqs. (32), (37), (42), (44), (48), (50), (51) and (53)](https://doi.org/10.1016/j.ijheatmasstransfer.2006.07.017)

## Parallel branch and distributed air balances

For branch `i`, `m_i = x_i m_total`, `x_i > 0` and `Σx_i = 1`. The last fraction is the dependent variable. The nonlinear residuals are `p_out,i(x) − p_out,last(x)`. One residual evaluation marches the full coil for the given fractions. A finite-difference Jacobian and damped Newton update use positive fractions and reduce the maximum outlet pressure difference. Convergence requires the outlet spread to be within `p_tol + 10⁻⁸ |Δp|`, where `p_tol` is 0.01 Pa for dry liquid water and 0.1 Pa for refrigerants and wet coils. Circuit pressure components are each summed along a branch, then mass-weighted for the coil report. Pressure remains absolute and `h_out = Σ m_i h_i,out / Σm_i`. [Cross, conservation in flow networks](https://www.ideals.illinois.edu/items/4876)

Tile `t` receives `m_t = m_air w_t / Σw_t` for weight `w_t` and equal tile area. The lane receives `m_lt = m_t A(l ∩ t)/A_t`. Its state is reconstructed from `Σ m_lt`, `Σ m_lt h_t` and `Σ m_lt W_t`, with enthalpy and humidity ratio on a dry-air basis. Tile and lane edges use a common integer coordinate scale for each axis. This prevents rounding artifacts at coincident edges. [First-order conservative remapping](https://doi.org/10.1175/1520-0493%281999%29127%3C2204%3AFASOCR%3E2.0.CO%3B2)

## Dry rectangular ports and pass balances

Let `β` be the smaller port side divided by the larger side, and use `Dh = 4A/P` for each port. For the fully developed rectangular duct with uniform wall temperature, the fitted Shah–London equations are

```text
Nu = 7.541 (1 − 2.610β + 4.970β² − 5.119β³ + 2.702β⁴ − 0.548β⁵)
fD Re = 96 (1 − 1.3553β + 1.9467β² − 1.7012β³ + 0.9564β⁴ − 0.2537β⁵)
```

The internal coefficient is `Nu k/Dh`. For each tube, `G = ṁ/(n_p w h)` is the mass flux through the ports and `Re = G Dh/μ`. Each cell pressure decrement is the sum of `fD (Δx/Dh) G²/(2ρmid)`, the supplied entry loss `K G²/(2ρin)` in the first cell, and acceleration `G²(vout − vin)` with `v = 1/ρ` and a unity momentum factor.

Within each pass, the tube flows sum to the total liquid flow and all outlet pressures converge to the common header pressure. The pass outlet enthalpy is `Σ(ṁtube htube,out)/ṁtotal`. Its reported pressure uses the same mass weighting over the converged tube outlets. The mixed state initializes the next pass. The whole-coil pressure budget sums the mass-weighted components from successive passes. [Shah and London (1978)](https://www.sciencedirect.com/book/monograph/9780120200511/laminar-flow-forced-convection-in-ducts) · [Cross (1936)](https://www.ideals.illinois.edu/items/4876)

### Full-path microchannel condensation

For dry heat transfer, the axial portion uses the crossflow effectiveness relation with air capacity rate and local sensible refrigerant capacity rate. Inside the dome, the effective refrigerant heat capacity is (h_dew − h_bubble)/(T_dew − T_bubble), with the isothermal limit for a pure fluid. Each portion has its own parallel air strip. The axial event residual is ṁ_ref(h_in − h_sat(P_out)) − Q_pred, where the boundary enthalpy is dew for a vapor portion and bubble for a condensing portion. The solver brackets zero in the portion length and carries the boundary state downstream. This preserves enthalpy and air area through mesh cells spanning an interface.

The port momentum balance is P_in − P_out = g_f L + G²(v_m,out − v_m,in). For single-phase fluid, v_m = 1/ρ. For a mixture with vapor mass quality x and Zivi void fraction α, v_m = x²/(αρ_v) + (1 − x)²/[(1 − α)ρ_l]. Endpoint limits are the pure-phase specific volumes. Charge uses α ρ_v + (1 − α)ρ_l in the dome and bulk density in sensible zones. The pass mixes outlet enthalpy by mass at a common static pressure. Header loss and charge are separate from this straight-port model. [Applicability and sources](physics-models.md#full-path-r32-and-r410a-microchannel-condensers)

### Microchannel pre-dryout evaporation

The heat-receiving port reverses the sign of heat in the same spatial balance. The bubble event has residual ṁ_ref[h_bubble(P_out) − h_in] − Q_pred. Air streams on either side of the event run in parallel. Each boiling span solves its heat flux with Kim–Mudawar's heat-flux-dependent film and friction. The accepted inlet, midpoint and outlet qualities must remain below the corresponding local dryout threshold evaluated for the span. [Applicability](physics-models.md#r32-and-r410a-microchannel-evaporators-with-subcooled-entry)

### Fully wet louvered passages

The sensible wet Colburn factor determines h = j G c_p Pr^(−2/3). The Lewis relation supplies moisture conductance from the same effective area and sensible conductance. The 0.1 mm liquid film adds conductive resistance between the air-water interface and the fin metal. For face pressure loss, the reduced reported flow is referenced to dry-air mass. The inlet and outlet momentum terms use local moist-air flow and specific volume as condensate drains. [Applicability](physics-models.md#fully-wet-louvered-microchannel-airside)

### Dry louvered fin airside

Use `G = ṁ_da(1+W)/A_c`, `Re_Lp = G L_p/μ` and `h = j G c_p Pr^(−2/3)`, with inlet humid-air transport and moist-gas heat capacity. Evaluate `j` and the external-area friction factor `f` using Kim and Bullard's Eqs. (13) and (14). Their Eq. (10) gives `η_f = tanh(mℓ)/(mℓ)`, `m² = 2h(1+t/D)/(k_f t)` and `ℓ = b/2−t`. The sensible air conductance is `h(A_p+η_f A_f)`. Use half a passage's airflow and conductance per active tube face and mix all strips by dry-air enthalpy. [Original equations](https://doi.org/10.1016/S0140-7007(01)00025-1)

With `A_o=A_p+A_f`, `σ=A_c/A_face` and moist-air specific volumes `v_i` and `v_o`, Eq. (12) gives

```text
Δp = (G²/2) [f(A_o/A_c)(v_i+v_o)/2 + (1+σ²)(v_o−v_i) + K_c v_i + K_e v_o]
```

The pressure iteration updates `v_o` at the mixed-air enthalpy, humidity ratio and solved absolute outlet pressure. It rejects pressure changes above 1% of inlet absolute pressure. The two supplied loss coefficients refer to maximum passage mass velocity. [Original pressure reduction](https://doi.org/10.1016/S0140-7007(01)00025-1)

## Cross-counterflow air interfaces

Each dry cell transfers signed duty `Q` between a circuit and an air lane. With dry-air mass flow `ṁ_da`, its outlet enthalpy is `h_air,out = h_air,in + Q/ṁ_da`. The corresponding liquid outlet is `h_w,out = h_w,in − Q/ṁ_w`. At every interface, the outlet of row `r` supplies the air inlet of row `r+1` in that same lane. The first row takes the inlet boundary condition. Both lane dry-air mass and humidity ratio remain fixed through the dry bank.

A water path crossing rows in reverse creates coupled thermal dependencies. A fluid-path sweep updates each air interface from its upstream cell. Convergence requires the largest absolute change of any interface enthalpy to be at most `1e−8 J/kg dry air + 4 n`, followed by the same check during the recorded sweep. Here `n = max over cells of (q_tol + 10⁻⁸ |Q|)/ṁ_da` is the air enthalpy resolution of the cell heat balances, where `q_tol` is the cell's heat tolerance. A phase boundary inside a cell adds its 5 µW location tolerance to `q_tol`. On dehumidifying surfaces `n` also includes the step tolerance of the wet air integration, 10⁻³ J/kg with plate fins and 10⁻⁵ J/kg without. Successive sweeps cannot agree more closely than a few cells' resolution. Anderson (1965) mixing of up to four earlier sweeps sets the interface states of the next one. A mixed state that is not moist air, or that cannot be rated, is replaced by the plain sweep result. Only a sweep's own change counts for convergence, so the accepted solution meets the same balance as without mixing. For a two-row analytical check with equal known cell conductance `G = ε C_min`, upstream and downstream air duties `a,b` obey `a = G(ΔT_in − b/C_w)` and `b = G(ΔT_in − a/C_air)`. Solving that pair directly supplies the independent cell-duty reference. [Dry liquid-water circuit applicability](physics-models.md#parallel-liquid-water-circuits-and-nonuniform-inlet-air)

## Air among tube rows of different length

A row of finned length `L_r` whose centers lie at the radial offset `e_r` from mid-depth ends at `x_r` on the mid-depth line, where `x_r + e_r θ(x_r) = L_r`. The row ends divide the face into stretches `k` with the shares `w_k` of its area, `Σ w_k = 1`. With even inlet air of density `ρ_in`, the face velocities `V_k` follow from

```text
Δp_k(V_k) + ½ ρ_in V_k² = X    for every stretch
Σ w_k V_k = V̄
S = X − ½ ρ_in V̄²
```

`Δp_k` is the static pressure change of the core that has the rows of the stretch, at `V_k` and with the outlet air of the stretch. `X` is the total pressure ahead of the coil less the static pressure behind it, and `S` is the air pressure loss of the coil at the mean face velocity `V̄`. Between two trials the loss of each stretch is taken as a power of its velocity, and the trials end when all `X` agree within 10⁻⁹. The friction part of the coil's loss is `S − Δp_acc`. `Δp_acc` is the [acceleration](#predicted-airside-film-and-core-momentum) of the mean flow through the mean free-flow area `Σ w_k A_min,k`, where `A_min,k` is that of a coil with the rows of the stretch along the whole face. Without a friction correlation `V_k ∝ N_k^(−1/1.6)`, with the number of rows `N_k`. The equal static pressure behind the coil and the equal total pressure ahead of it are those of parallel flow paths between two plenums. [Model and limits](physics-models.md#tube-rows-of-different-length)

## Fan and system total-pressure balance

Let `Q` be the actual inlet volume flow, `v_da,in` be inlet volume per unit dry-air mass, `ρ` be inlet moist-air density, and `s = ρ/ρ_ref`. The rating receives `ṁ_da = Q/v_da,in`. The fan supplies `s × Δp_fan,ref(Q)` and the external system consumes `s × K_ext × Q²`. All pressure differences are in Pa. The external coefficient has units Pa·s²/m⁶.

At each core face the velocity pressure is `p_v = ρ u²/2 = (ṁ_da/A_face)² (1 + W) v_da/2`, with local humidity ratio `W` and volume per unit dry-air mass `v_da`. The core total loss is the core static loss minus `p_v,out − p_v,in`. At a wet coil the two values of `(1 + W)` account for the removed condensate. With conserved moist-air mass in the dry case, the expression simplifies to `Δp_friction + Δp_acceleration/(1+σ²)` with `σ = A_min/A_face`. The flow solves `s Δp_fan,ref(Q) − Δp_core,total(Q) − s K_ext Q² = 0`. With a static curve, `Δp_fan,ref` is `Δp_total − p_v,outlet`: the fan outlet velocity pressure leaves both sides when it is dissipated at a free discharge. Shaft power is `s P_ref(Q)` and fan efficiency is `Q Δp_fan,ref(Q) / P_ref(Q)`. On an interval from `(Q₀, p₀, P₀)` with slopes `s_p ≤ 0` and `s_P`, the margin `P_ref − Q Δp_fan,ref = A t² + B t + C` with `t = Q − Q₀`, `A = −s_p`, `B = s_P − p₀ − s_p Q₀` and `C = P₀ − Q₀ p₀` is convex, and its least value inside the interval is at `t = −B/(2A)`. A curve whose margin is negative there is rejected. [AMCA pressure definitions](https://www.amca.org/assets/resources/public/Standards%20for%20Member%20Download/amca-201-23.pdf) · [Kays–London as applied by Wang et al.](https://doi.org/10.1115/1.2824075)

## Cabinet airflow

Air in the cabinet has one density `ρ`. The steady balances are `∇·u = 0` and `∇·(u u) = −∇p/ρ + ∇·[(ν + ν_t)(∇u + ∇uᵀ)]` with `ν_t = 0.09 k²/ε`. `k` and `ε` follow their standard transport equations with `C₁ = 1.44`, `C₂ = 1.92`, `σ_k = 1` and `σ_ε = 1.3`. The production is `ν_t S Ω`, with strain rate `S` and rotation rate `Ω`. The logarithmic wall law sets the shear at solid surfaces.

On a coil face with local face velocity `v`, the pressure inside the cabinet follows from the coil's total loss: `p_out,tot − p_in = Δp_coil(v)` for air drawn in, plus the velocity pressure inside, and the reverse for air blown out. On a fan ring the axial velocity is `Q/[π(R² − r_h²)]`. The static pressure fan `i` must supply is the mean over its ring, and its flow `Q_i` moves until this equals `s Δp_fan(Q_i) − s K_ext (Σ_j Q_j)² − K_in ρ v_ring,i²/2`, with density ratio `s`. The external resistance is common to the fans and carries their total flow, so every fan sees the same external loss; with `N` equal flows it is `s K_ext (N Q)²`. Each iteration updates the fans from the total of the previous one, and the Newton slope of fan `i` lets the total move with its own flow. A total-pressure curve also loses `ρ (Q/A_opening)²/2`.

The equations are discretized with finite volumes on a staggered rectangular grid and a van Leer limiter, coupled with SIMPLEC (Van Doormaal and Raithby 1984). Conjugate gradients with a multigrid preconditioner solve the pressure correction.

## Distributed liquid microchannel headers

Index tube junctions from the supply inlet `i = 0` to the last tube `i = n − 1`. For positive tube mass flows `m_i` with sum `M`, the incoming supply flow is `S_i = Σ_{j≥i} m_j`. The opposite-end collector discharges at `n − 1` with outgoing flow `C_i = Σ_{j≤i} m_j`. The same-end collector discharges at 0 with outgoing flow `C_i = Σ_{j≥i} m_j`. On a rail with area `A`, diameter `D`, bulk density `ρ`, viscosity `μ` and span `L` equal to the transverse pitch, set `q(m) = (m/A)²/(2ρ)` and `F(m) = f(Re, ε/D) (L/D) q(m)`, where `Re = mD/(Aμ)` and `f` is the Darcy factor.

```
p_supply[i] − p_supply[i+1] = F(S[i+1]) + K_supply q(S[i]) + q(S[i+1]) − q(S[i])
p_opposite[i] − p_opposite[i+1] = F(C[i]) + K_return q(C[i+1]) + q(C[i+1]) − q(C[i])
p_same[i] − p_same[i−1] = F(C[i]) + K_return q(C[i−1]) + q(C[i−1]) − q(C[i])
```

For each trial mass split, march each tube from its calculated supply pressure and common inlet enthalpy. Subtract the collector span losses on that tube's path to the selected discharge from its outlet pressure. The flow solve equalizes these candidates for the absolute collector discharge pressure. The local mixed enthalpy uses the same included tubes as the corresponding collector flow sum. The discharge enthalpy is `Σ(m_i h_out,i)/M`. The total reported pressure components sum each supply–tube–collector path with weight `m_i/M`. Pressure recovery appears as a negative contribution to the signed acceleration component. [Physical assumptions and sources](physics-models.md#distributed-liquid-microchannel-headers)

## Saturated rectangular-port condensation diagnostic

At vapor mass quality `x`, use phase mass fluxes `G_l = G(1 − x)` and `G_v = Gx`, Reynolds numbers `Re_i = G_i D_h/μ_i`, and positive phase friction gradients `F_i = 2 f_i G_i²/(ρ_i D_h)`. The shape-dependent Fanning Poiseuille factor applies below `Re_i = 2000`. The two published turbulent expressions switch at `Re_i = 20,000`. From the actual phase Reynolds pairing, Table 5 gives `C` as a function of `G D_h/μ_l`, `Su_vo = ρ_v σ D_h/μ_v²`, and `ρ_l/ρ_v`. Compute the friction gradient as `F = F_l + F_v + C √F_l √F_v`. This form avoids the inverse powers of the Martinelli parameter in the liquid-side multiplier. [Kim and Mudawar, 2012](https://doi.org/10.1016/j.ijheatmasstransfer.2012.02.047)

The film uses the vapor multiplier `φ_v = √(F/F_v)` and the separate turbulent–turbulent parameter `X_tt = [(1 − x)/x]^0.9 (μ_l/μ_v)^0.1 √(ρ_v/ρ_l)`. The shear Nusselt term is `0.048 Re_l^0.69 Pr_l^0.34 φ_v/X_tt`. When the modified Weber number from Eq. (15) is at or below `7 X_tt^0.2`, combine that term with `3.2 × 10⁻⁷ Re_l^(−0.38) Su_vo^1.39` in quadrature. Multiply the applicable Nusselt number by `k_l/D_h` for the local film. The diagnostic retains the published regime switches. [Kim and Mudawar, 2013](https://doi.org/10.1016/j.ijheatmasstransfer.2012.09.032)

### Rectangular-port straight-friction candidate

For Jige–Inoue–Koyama (2016), use the full mass flux in each single-phase reference, `Re_io = G D_h/μ_i`. For `Re_io ≤ 1500`, the Fanning factor is `f_io = C_β/Re_io`. The rectangular Poiseuille factor is `C_β = 24(1 − 1.3553β + 1.9467β² − 1.7012β³ + 0.9564β⁴ − 0.2537β⁵)` for short-to-long side ratio `β`. Above 1500 use `f_io = 0.046/Re_io^0.2`.

```text
Φ_vo² = x^1.8 + (1 − x)^1.8 (ρ_v/ρ_l) (f_lo/f_vo)
        + 0.65 x^0.68 (1 − x)^0.43 (μ_l/μ_v)^1.25 (ρ_v/ρ_l)^0.75
F_vo = 2 f_vo G²/(ρ_v D_h)
F = Φ_vo² F_vo
```

`F` is the positive straight friction gradient in Pa/m. [Jige, Inoue and Koyama (2016)](https://doi.org/10.1016/j.ijrefrig.2016.03.020) · [Equations as reproduced by Huang et al. (2024), Eqs. (31), (33)–(34)](https://doi.org/10.3390/en17205105)

### Wall-dependent rectangular-port film

In the Jige–Koyama film, each auxiliary Fanning factor `f_io` uses the total mass flux Reynolds number `G D_h/μ_i`. It is `16/Re_io` below 1500 and `0.046/Re_io^0.2` above or at 1500. The film multiplier is

```text
Φ_vo² = x^1.8 + (1 − x)^1.8 (ρ_v/ρ_l) (f_lo/f_vo)
        + 0.65 x^0.68 (1 − x)^0.43 (μ_l/μ_v)^1.25 (ρ_v/ρ_l)^0.75
Nu_F = √(Φ_vo² f_vo ρ_l/ρ_v) √Re_l (0.6 + 0.06 Re_l^0.4 Pr_l^0.3)/(1 − x)
Nu_S = 0.51 [ρ_l (h_v − h_l) σ D_h/(μ_l k_l ΔT)]^0.25
ξ = x/[x + (1 − x)ρ_v/ρ_l]
Nu = ξ (Nu_F³ + Nu_S³)^(1/3) + (1 − ξ) Nu_Ls
```

Here `ΔT = T_sat − T_wall,inner`. The liquid-slug term `Nu_Ls` is 3.6 below liquid Reynolds number 2000. At and above 2000 it is `(f_L/2)(Re_l − 1000) Pr_l/[1 + 12.7 √(f_L/2)(Pr_l^(2/3) − 1)]` with `f_L = (3.64 log10(Re_l) − 3.28)^(−2)`. The heat flux is `q″ = (k_l/D_h) Nu ΔT`. At fixed state its derivative is `(k_l/D_h)[ξ Nu_An (1 − 0.25 (Nu_S/Nu_An)³) + (1 − ξ) Nu_Ls]`, positive for the admissible terms. The inverse uses this derivative within a bracket and falls back to the midpoint whenever a Newton step leaves it. [Jige and Koyama, Table 3](https://doi.org/10.11322/tjsrae.29.421)

### Axial rectangular-port condensation

With short-to-long side ratio `β`, the long side is `b = D_h(1 + β)/(2β)`, the flow area is `A = βb²` and the internal wetted perimeter is `P_w = 4A/D_h`. Prescribing `q″ > 0` out of the refrigerant gives `ṁ = GA` and `h(z) = h_in − 4q″z/(G D_h)`. At local absolute pressure, `x = (h − h_l)/(h_v − h_l)`.

```text
α = x / [x + (1 − x)(ρ_v/ρ_l)^(2/3)]
J = G² [x²/(αρ_v) + (1 − x)²/((1 − α)ρ_l)]
p_i − p_i+1 = Δz F(p_mid, x_mid) + J_i+1 − J_i
```

`α` is the Zivi cross-sectional vapor fraction and `J` is momentum flux in pascals. Evaluating `J` in factored form avoids cancellation in `1 − α`. A negative acceleration term represents static pressure recovery. The cell uses the arithmetic midpoint in pressure and enthalpy for the friction quadrature, with a bracketed solve in pressure-loss coordinates. Trial states may use the nearest bounded quality in the closures during the solve. Accepted states satisfy the original, unclamped quality constraints and the absolute cell momentum tolerance of 2 × 10⁻⁸ Pa. For the prescribed uniform heat flux, the area-weighted average wall subcooling yields `h_eff = q″/mean(ΔT_wall)`, the harmonic mean of the local film coefficients. [Zivi (1964)](https://doi.org/10.1115/1.3687113) · [Separated acceleration in rectangular-port tests](https://doi.org/10.3390/en18185010)

For `N` identical equally fed ports, use `G = ṁ_total/(NA)`. Each zone of length `L_i` has internal area `A_i = N P_w L_i` and prescribed removal `Q_i = q″_i A_i`. The preceding zone's predicted pressure and quality become the next inlet. The specimen effective film is `ΣQ_i / Σ(Q_i/h_eff,i)`. Straight friction sums over zones, and signed acceleration is the difference between the final and initial momentum fluxes. [Campaign assumptions](experimental-validation.md#matched-rectangular-multiport-tests)

The paired campaign substitutes the [Jige–Inoue–Koyama straight-friction gradient](#rectangular-port-straight-friction-candidate) for `F(p_mid, x_mid)` in a second march. Both advances use the same inlet, prescribed enthalpy schedule and acceleration equation. Because friction changes the predicted pressure, vapor quality is recovered at the pressure of each model. The pressure solve requires the original residual tolerance across the Reynolds-number switch and stops if its bracket reaches adjacent representable pressures without satisfying that tolerance.
