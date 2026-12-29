use std::{
    collections::BTreeMap,
    error::Error as _,
    ffi::{CStr, CString, c_char, c_double, c_int, c_long},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, RwLock, RwLockReadGuard, RwLockWriteGuard},
};

use libloading::Library;
use thermocoil_core::{
    Error, Result,
    model::{
        AirBackend, AirProperties, AirState, AirTransport, CondenserFluid, CondenserSaturation,
        FluidBackend, FluidInput, FluidProperties, FluidState, HumidityInput, Phase,
        R134aSaturation, SaturatedPhase, SaturationEndpoints, Transport, finite, validate_humidity,
    },
    nonnegative, positive,
    units::{EnthalpyJKg, PressurePa, TemperatureK},
};

use crate::saturation_curve::SaturationCurve;

type Props = unsafe extern "C" fn(
    *const c_char,
    *const c_char,
    c_double,
    *const c_char,
    c_double,
    *const c_char,
) -> c_double;
type HumidProps = unsafe extern "C" fn(
    *const c_char,
    *const c_char,
    c_double,
    *const c_char,
    c_double,
    *const c_char,
    c_double,
) -> c_double;
type PhaseProps = unsafe extern "C" fn(
    *const c_char,
    c_double,
    *const c_char,
    c_double,
    *const c_char,
    *mut c_char,
    c_int,
) -> c_long;
type Global = unsafe extern "C" fn(*const c_char, *mut c_char, c_int) -> c_long;
type StateFactory =
    unsafe extern "C" fn(*const c_char, *const c_char, *mut c_long, *mut c_char, c_long) -> c_long;
type StateUpdate =
    unsafe extern "C" fn(c_long, c_long, c_double, c_double, *mut c_long, *mut c_char, c_long);
type StateOutput =
    unsafe extern "C" fn(c_long, c_long, *mut c_long, *mut c_char, c_long) -> c_double;
type NameIndex = unsafe extern "C" fn(*const c_char) -> c_long;

/// CoolProp's low-level `AbstractState` API. `PropsSI` repeats the equilibrium
/// solve for every output; a state solved once by `AbstractState_update` reads
/// all its outputs without another flash.
#[derive(Clone, Copy)]
struct LowLevel {
    factory: StateFactory,
    update: StateUpdate,
    output: StateOutput,
    param_index: NameIndex,
    pair_index: NameIndex,
}

/// Idle `AbstractState` handles by fluid reference.
type StatePool = Mutex<BTreeMap<String, Vec<c_long>>>;

/// An `AbstractState` handle leased to one thread. Dropping it returns the
/// handle to the pool, so concurrent ratings never share a handle.
struct Lease<'a> {
    pool: &'a StatePool,
    reference: String,
    handle: c_long,
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        if let Ok(mut pool) = self.pool.lock() {
            pool.entry(std::mem::take(&mut self.reference))
                .or_default()
                .push(self.handle);
        }
    }
}

/// The state that supplies a flash's outputs. Each read takes the native lock.
enum Native<'a> {
    /// High-level `PropsSI` at pressure and one other input.
    Props {
        coolprop: &'a CoolProp,
        fluid: &'a CStr,
        pressure: f64,
        key: &'a CStr,
        value: f64,
    },
    /// A leased `AbstractState` handle updated to the requested state.
    State { api: LowLevel, lease: Lease<'a> },
}

impl Native<'_> {
    /// Moves a leased state to another pair of inputs.
    fn update(&self, pair: &CStr, first: f64, second: f64) -> Result<()> {
        let Self::State { api, lease } = self else {
            return Err(Error::Property(
                "only a leased CoolProp state can be updated".into(),
            ));
        };
        let mut message = [0 as c_char; 512];
        let mut code: c_long = 0;
        {
            let _shared = state_lock()?;
            // SAFETY: as in `CoolProp::native`: the pair name is
            // NUL-terminated and the leased handle belongs to this thread.
            unsafe {
                let pair = (api.pair_index)(pair.as_ptr());
                (api.update)(
                    lease.handle,
                    pair,
                    first,
                    second,
                    &mut code,
                    message.as_mut_ptr(),
                    message.len() as c_long,
                );
            }
        }
        if code != 0 {
            return Err(Error::Property(format!(
                "CoolProp update: {}",
                bounded_string(&message).unwrap_or_default()
            )));
        }
        Ok(())
    }

    fn get(&self, output: &CStr) -> Result<f64> {
        match self {
            &Self::Props {
                coolprop,
                fluid,
                pressure,
                key,
                value,
            } => exclusive(|| {
                coolprop.checked(output, unsafe {
                    // SAFETY: all strings are NUL-terminated and only scalars cross the ABI.
                    (coolprop.props)(
                        output.as_ptr(),
                        c"P".as_ptr(),
                        pressure,
                        key.as_ptr(),
                        value,
                        fluid.as_ptr(),
                    )
                })
            }),
            Self::State { api, lease } => {
                let mut message = [0 as c_char; 512];
                let mut code: c_long = 0;
                let value = {
                    let _shared = state_lock()?;
                    // SAFETY: the parameter name is NUL-terminated, the leased
                    // handle came from this library's factory and no other
                    // thread holds it, and the message buffer is writable for
                    // the length passed.
                    unsafe {
                        let param = (api.param_index)(output.as_ptr());
                        (api.output)(
                            lease.handle,
                            param,
                            &mut code,
                            message.as_mut_ptr(),
                            message.len() as c_long,
                        )
                    }
                };
                if code != 0 || !value.is_finite() || value.abs() >= 1e90 {
                    return Err(Error::Property(format!(
                        "CoolProp {}: {}",
                        output.to_string_lossy(),
                        bounded_string(&message).unwrap_or_default()
                    )));
                }
                Ok(value)
            }
        }
    }

    /// The phase CoolProp assigns to this state. `PhaseSI` is `PropsSI("Phase")`
    /// on a fresh state, so a solved state reads the same index directly.
    fn phase(&self, name: &str) -> Result<Phase> {
        let label = match self {
            &Self::Props {
                coolprop,
                fluid,
                pressure,
                key,
                value,
            } => exclusive(|| {
                let mut label = [0 as c_char; 96];
                // SAFETY: the label buffer is writable for the reported byte capacity.
                let ok = unsafe {
                    (coolprop.phase)(
                        c"P".as_ptr(),
                        pressure,
                        key.as_ptr(),
                        value,
                        fluid.as_ptr(),
                        label.as_mut_ptr(),
                        label.len() as c_int,
                    )
                };
                let label = bounded_string(&label)?;
                if ok <= 0 || phase_from_label(&label).is_none() {
                    let detail = coolprop.global_string(c"errstring").unwrap_or_default();
                    return Err(Error::Property(format!(
                        "{name} phase query returned {label:?}: {detail}"
                    )));
                }
                Ok(label)
            })?,
            Self::State { .. } => {
                // CoolProp's `phases` enumeration, in declaration order.
                const LABELS: [&str; 7] = [
                    "liquid",
                    "supercritical",
                    "supercritical_gas",
                    "supercritical_liquid",
                    "critical_point",
                    "gas",
                    "twophase",
                ];
                let index = self.get(c"Phase")?;
                let label = (index >= 0.0 && index.fract() == 0.0)
                    .then(|| LABELS.get(index as usize))
                    .flatten()
                    .ok_or_else(|| {
                        Error::Property(format!("{name} phase query returned index {index}"))
                    })?;
                (*label).to_owned()
            }
        };
        phase_from_label(&label)
            .ok_or_else(|| Error::Property(format!("{name} phase query returned {label:?}")))
    }
}

fn phase_from_label(label: &str) -> Option<Phase> {
    Some(match label {
        "liquid" => Phase::Liquid,
        "gas" => Phase::Gas,
        "twophase" => Phase::TwoPhase,
        "supercritical" => Phase::Supercritical,
        // CoolProp labels T > T_c at p < p_c "supercritical_gas". Below the
        // critical pressure that state is a single-phase vapor that cools
        // through ordinary superheat to the dew point, so the coil models
        // treat it as gas.
        "supercritical_gas" => Phase::Gas,
        "supercritical_liquid" => Phase::SupercriticalLiquid,
        "critical_point" => Phase::CriticalPoint,
        _ => return None,
    })
}

// CoolProp's high-level functions (`PropsSI`, `HAPropsSI`, `PhaseSI`, global
// strings) and its `AbstractState` handle registry keep process-wide state, so
// they hold this lock exclusively. Updating and reading a leased
// `AbstractState` touches only that state and a registry lookup, so those
// calls share the lock and run in parallel.
static NATIVE_CALL: RwLock<()> = RwLock::new(());
// Native worker threads can retain C++ thread-local state. Keep successful
// loads for the process lifetime so dropping a rating cannot unload the DLL.
static NATIVE_LIBRARIES: OnceLock<Mutex<BTreeMap<PathBuf, CoolProp>>> = OnceLock::new();
// CoolProp 8 HEOS pressure flashes classify quality within this endpoint
// tolerance as two-phase, even when the computed quality is outside [0, 1].
const HEOS_QUALITY_ENDPOINT_TOLERANCE: f64 = 1e-9;
/// Newton solve of a single-phase `P–h` state: enthalpy distance from
/// saturation and share of the critical pressure within which it applies, its
/// closing temperature step and its step limit.
const PH_NEWTON_MARGIN_J_KG: f64 = 50.0;
const PH_NEWTON_PRESSURE_SHARE: f64 = 0.9;
const PH_NEWTON_TOLERANCE_K: f64 = 1e-10;
const PH_NEWTON_STEPS: usize = 12;

/// Exclusive use of CoolProp's process-wide state.
fn native_lock() -> Result<RwLockWriteGuard<'static, ()>> {
    NATIVE_CALL
        .write()
        .map_err(|_| Error::Property("CoolProp call lock is poisoned".into()))
}

/// Shared use, for calls on a leased `AbstractState`.
fn state_lock() -> Result<RwLockReadGuard<'static, ()>> {
    NATIVE_CALL
        .read()
        .map_err(|_| Error::Property("CoolProp call lock is poisoned".into()))
}

/// Runs `work` with exclusive use of CoolProp's process-wide state, on the
/// CoolProp thread. Every high-level call (`PropsSI`, `HAPropsSI`, `PhaseSI`,
/// global strings) and the `AbstractState` factory go through here.
fn exclusive<T: Send>(work: impl FnOnce() -> Result<T> + Send) -> Result<T> {
    let _guard = native_lock()?;
    native_thread::run(work)?
}

/// One thread, alive for the whole process, that makes CoolProp's high-level
/// calls.
///
/// CoolProp keeps C++ `thread_local` state for each thread that calls it; the
/// humid-air backends behind `HAPropsSI` are one example. With the MinGW-w64
/// runtime shipped beside the Windows library, winpthreads runs those
/// destructors when the thread exits. That happens after libgcc's emulated-TLS
/// cleanup may already have freed the objects. A destructor then reads freed
/// memory and can fault. `LdrShutdownThread` swallows the fault and abandons
/// `_pthread_cleanup_dest` with winpthreads' key lock still read-held.
/// libstdc++'s `DLL_PROCESS_DETACH` later calls `pthread_key_delete`, which
/// takes that lock for writing, so `ExitProcess` waits for ever. The rating
/// worker threads exit after each circuit batch, so the hang appeared at
/// random after a complete rating.
///
/// With all of that state on this thread, worker threads that exit hold none
/// of it. `ExitProcess` terminates this thread without running its destructors.
/// CoolProp serialized these calls already, so running them on one thread
/// costs only a hand-off.
mod native_thread {
    use std::{
        cell::Cell,
        panic::{self, AssertUnwindSafe},
        sync::{OnceLock, mpsc},
        thread,
    };

    use thermocoil_core::{Error, Result};

    type Job = Box<dyn FnOnce() + Send + 'static>;

    static JOBS: OnceLock<std::result::Result<mpsc::Sender<Job>, String>> = OnceLock::new();

    thread_local! {
        static ON_NATIVE_THREAD: Cell<bool> = const { Cell::new(false) };
    }

    fn stopped() -> Error {
        Error::Property("the CoolProp thread has stopped".into())
    }

    fn jobs() -> Result<&'static mpsc::Sender<Job>> {
        JOBS.get_or_init(|| {
            let (sender, receiver) = mpsc::channel::<Job>();
            thread::Builder::new()
                .name("coolprop".into())
                .spawn(move || {
                    ON_NATIVE_THREAD.set(true);
                    // The sender is static, so this loop ends only with the process.
                    for job in receiver {
                        job();
                    }
                })
                .map(|_| sender)
                .map_err(|error| error.to_string())
        })
        .as_ref()
        .map_err(|error| Error::Property(format!("cannot start the CoolProp thread: {error}")))
    }

    /// Runs `work` on the CoolProp thread and waits for it. A panic in `work`
    /// resumes on the calling thread.
    pub(super) fn run<T: Send>(work: impl FnOnce() -> T + Send) -> Result<T> {
        if ON_NATIVE_THREAD.get() {
            return Ok(work());
        }
        let (done, outcome) = mpsc::sync_channel(1);
        let job: Box<dyn FnOnce() + Send + '_> = Box::new(move || {
            let _ = done.send(panic::catch_unwind(AssertUnwindSafe(work)));
        });
        // SAFETY: only the lifetime is erased. The job borrows from the
        // caller's frame, which outlives it: a job that fails to send comes
        // back in the error and drops here, and a sent job has finished with
        // `work` before `outcome` yields. The worker catches every panic and
        // never stops while `JOBS` holds the sender, so no queued job is
        // dropped unrun on that thread.
        let job: Job = unsafe { std::mem::transmute(job) };
        jobs()?.send(job).map_err(|_| stopped())?;
        match outcome.recv() {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(payload)) => panic::resume_unwind(payload),
            Err(_) => Err(stopped()),
        }
    }
}

#[derive(Clone)]
pub struct CoolProp {
    _library: Arc<Library>,
    props: Props,
    humid: HumidProps,
    phase: PhaseProps,
    global: Global,
    low_level: Option<LowLevel>,
    /// Idle `AbstractState` handles of pure or pseudo-pure HEOS fluids, one
    /// per concurrent use. Never held while taking the native call lock.
    states: Arc<StatePool>,
    /// Interpolated saturation curves of R134a, R32 and R410A.
    curves: Arc<[SaturationCurve; 3]>,
    version: String,
}

impl CoolProp {
    pub fn open(path: &Path) -> Result<Self> {
        if !path.is_absolute() {
            return Err(Error::Property(
                "CoolProp shared-library path must be absolute".into(),
            ));
        }
        let resolved = path.canonicalize().map_err(|error| {
            Error::Property(format!("cannot locate {}: {error}", path.display()))
        })?;
        let mut libraries = NATIVE_LIBRARIES
            .get_or_init(Mutex::default)
            .lock()
            .map_err(|_| Error::Property("CoolProp library registry lock is poisoned".into()))?;
        if let Some(provider) = libraries.get(&resolved) {
            return Ok(provider.clone());
        }
        // SAFETY: the operator supplies a trusted local DLL or SO compiled for
        // the documented C ABI. The loader reference outlives the copied pointers.
        let library = load_library(&resolved).map_err(|error| {
            let detail = error
                .source()
                .map_or_else(String::new, |source| format!(": {source}"));
            let hint = if missing_dependency(&error) {
                ". Windows could not load a library that CoolProp depends on. Keep its runtime DLLs (for a MinGW build: libstdc++-6.dll, libgcc_s_seh-1.dll and libwinpthread-1.dll) in the same folder"
            } else {
                ""
            };
            Error::Property(format!(
                "cannot load {}: {error}{detail}{hint}",
                path.display()
            ))
        })?;
        // SAFETY: the required unmangled exports and signatures come from CoolPropLib.h.
        // Both supported targets are 64-bit, where the platform C ABI matches these exports.
        let mut provider = unsafe {
            Self {
                props: *library.get::<Props>(b"PropsSI\0").map_err(missing_symbol)?,
                humid: *library
                    .get::<HumidProps>(b"HAPropsSI\0")
                    .map_err(missing_symbol)?,
                phase: *library
                    .get::<PhaseProps>(b"PhaseSI\0")
                    .map_err(missing_symbol)?,
                global: *library
                    .get::<Global>(b"get_global_param_string\0")
                    .map_err(missing_symbol)?,
                low_level: (|| {
                    Some(LowLevel {
                        factory: *library
                            .get::<StateFactory>(b"AbstractState_factory\0")
                            .ok()?,
                        update: *library.get::<StateUpdate>(b"AbstractState_update\0").ok()?,
                        output: *library
                            .get::<StateOutput>(b"AbstractState_keyed_output\0")
                            .ok()?,
                        param_index: *library.get::<NameIndex>(b"get_param_index\0").ok()?,
                        pair_index: *library.get::<NameIndex>(b"get_input_pair_index\0").ok()?,
                    })
                })(),
                states: Arc::default(),
                curves: Arc::default(),
                _library: Arc::new(library),
                version: String::new(),
            }
        };
        let version = exclusive(|| provider.global_string(c"version"))?;
        provider.version = version;
        if provider.version.is_empty() {
            return Err(Error::Property("CoolProp returned an empty version".into()));
        }
        libraries.insert(resolved, provider.clone());
        Ok(provider)
    }

    pub fn fluids(&self) -> Result<Vec<String>> {
        let mut names: Vec<_> = exclusive(|| self.global_string(c"FluidsList"))?
            .split(',')
            .map(str::to_owned)
            .collect();
        names.sort_unstable();
        Ok(names)
    }

    pub fn predefined_mixtures(&self) -> Result<Vec<String>> {
        let mut names: Vec<_> = exclusive(|| self.global_string(c"predefined_mixtures"))?
            .split(',')
            .filter(|name| name.ends_with(".mix"))
            .map(str::to_owned)
            .collect();
        names.sort_unstable();
        names.dedup();
        Ok(names)
    }

    fn global_string(&self, key: &CStr) -> Result<String> {
        let mut buffer = vec![0 as c_char; 16_384];
        // SAFETY: the buffer is writable for the full length passed and the key is NUL-terminated.
        let ok = unsafe { (self.global)(key.as_ptr(), buffer.as_mut_ptr(), buffer.len() as c_int) };
        if ok <= 0 {
            return Err(Error::Property(format!(
                "CoolProp could not read {}",
                key.to_string_lossy()
            )));
        }
        bounded_string(&buffer)
    }

    /// The state at absolute `pressure` and one other input: `T`, `Hmass`,
    /// `Smass` or `Q`. A pure or pseudo-pure fluid is solved once into a cached
    /// `AbstractState`. Mixtures given by mole fraction use `PropsSI`, as does
    /// any state the low-level solve rejects, so failures report as before.
    /// Takes the native lock itself; call without holding it.
    fn native<'a>(
        &'a self,
        reference: &str,
        fluid: &'a CStr,
        pressure: f64,
        key: &'a CStr,
        value: f64,
    ) -> Result<Native<'a>> {
        let props = Native::Props {
            coolprop: self,
            fluid,
            pressure,
            key,
            value,
        };
        let Some(api) = self.low_level else {
            return Ok(props);
        };
        if reference.contains(['[', '&', '.']) {
            return Ok(props);
        }
        let (pair, first, second) = match key.to_bytes() {
            b"T" => (c"PT_INPUTS", pressure, value),
            b"Hmass" => (c"HmassP_INPUTS", value, pressure),
            b"Smass" => (c"PSmass_INPUTS", pressure, value),
            b"Q" => (c"PQ_INPUTS", pressure, value),
            _ => return Ok(props),
        };
        let idle = self
            .states
            .lock()
            .map_err(|_| Error::Property("CoolProp state pool lock is poisoned".into()))?
            .get_mut(reference)
            .and_then(Vec::pop);
        let mut message = [0 as c_char; 512];
        let mut code: c_long = 0;
        let handle = if let Some(handle) = idle {
            handle
        } else {
            let Ok(name) = CString::new(reference) else {
                return Ok(props);
            };
            let created = exclusive(|| {
                let mut message = [0 as c_char; 512];
                let mut code: c_long = 0;
                // SAFETY: both names are NUL-terminated and the message buffer
                // is writable for the length passed. The exclusive lock keeps
                // the handle registry from changing under another thread's lookup.
                let handle = unsafe {
                    (api.factory)(
                        c"HEOS".as_ptr(),
                        name.as_ptr(),
                        &mut code,
                        message.as_mut_ptr(),
                        message.len() as c_long,
                    )
                };
                Ok((code == 0).then_some(handle))
            })?;
            let Some(handle) = created else {
                return Ok(props);
            };
            handle
        };
        let lease = Lease {
            pool: &self.states,
            reference: reference.to_owned(),
            handle,
        };
        {
            let _shared = state_lock()?;
            // SAFETY: the pair name is NUL-terminated; the handle came from this
            // library's factory and is leased to this thread alone.
            unsafe {
                let pair = (api.pair_index)(pair.as_ptr());
                (api.update)(
                    handle,
                    pair,
                    first,
                    second,
                    &mut code,
                    message.as_mut_ptr(),
                    message.len() as c_long,
                );
            }
        }
        if code != 0 {
            return Ok(props);
        }
        Ok(Native::State { api, lease })
    }

    /// A superheated or subcooled state at pressure and enthalpy, from Newton
    /// steps `ΔT = (h − h(p, T)) / c_p` on `P–T` updates that start at the
    /// saturation point of the tabulated curve. CoolProp's own `P–h` solve
    /// brackets the temperature and costs about three times as much. `None`
    /// near the saturation boundary or the critical pressure, for other
    /// fluids, and when the steps do not settle: CoolProp's solve then
    /// answers.
    fn single_phase_ph<'a>(
        &'a self,
        reference: &str,
        fluid: &'a CStr,
        pressure: PressurePa,
        enthalpy: f64,
    ) -> Option<Native<'a>> {
        let kind = match reference {
            "R134a" => CondenserFluid::R134a,
            "R32" => CondenserFluid::R32,
            "R410A" => CondenserFluid::R410a,
            _ => return None,
        };
        let saturation = self.condenser_saturation(kind, pressure).ok()?;
        let ends = saturation.endpoints;
        if pressure.0 > PH_NEWTON_PRESSURE_SHARE * ends.critical_pressure_pa.0 {
            return None;
        }
        let gas = enthalpy > ends.vapor.enthalpy_j_kg.0 + PH_NEWTON_MARGIN_J_KG;
        if !gas && enthalpy >= ends.liquid.enthalpy_j_kg.0 - PH_NEWTON_MARGIN_J_KG {
            return None;
        }
        let (edge, boundary) = if gas {
            (ends.vapor, saturation.dew_temperature_k.0)
        } else {
            (ends.liquid, ends.temperature_k.0)
        };
        let within = |t: f64| {
            if gas {
                t.max(boundary)
            } else {
                t.min(boundary)
            }
        };
        let mut t = within(boundary + (enthalpy - edge.enthalpy_j_kg.0) / edge.transport.cp_j_kgk);
        let state = self
            .native(reference, fluid, pressure.0, c"T", t)
            .ok()
            .filter(|state| matches!(state, Native::State { .. }))?;
        for _ in 0..PH_NEWTON_STEPS {
            let step = (enthalpy - state.get(c"Hmass").ok()?) / state.get(c"Cpmass").ok()?;
            if !step.is_finite() {
                return None;
            }
            if step.abs() <= PH_NEWTON_TOLERANCE_K {
                let expected = if gas { Phase::Gas } else { Phase::Liquid };
                return (state.phase(reference).ok()? == expected).then_some(state);
            }
            t = within(t + step);
            state.update(c"PT_INPUTS", pressure.0, t).ok()?;
        }
        None
    }

    /// The bubble and dew points from CoolProp's own equilibrium solve.
    fn solve_saturation(
        &self,
        fluid: CondenserFluid,
        pressure: PressurePa,
    ) -> Result<CondenserSaturation> {
        let (reference, name) = match fluid {
            CondenserFluid::R134a => ("R134a", c"HEOS::R134a"),
            CondenserFluid::R32 => ("R32", c"HEOS::R32"),
            CondenserFluid::R410a => ("R410A", c"HEOS::R410A"),
        };
        let phase = |state: &Native| -> Result<SaturatedPhase> {
            Ok(SaturatedPhase {
                enthalpy_j_kg: EnthalpyJKg(state.get(c"Hmass")?),
                entropy_j_kgk: state.get(c"Smass")?,
                density_kg_m3: state.get(c"Dmass")?,
                transport: Transport {
                    viscosity_pa_s: state.get(c"VISCOSITY")?,
                    conductivity_w_mk: state.get(c"CONDUCTIVITY")?,
                    cp_j_kgk: state.get(c"Cpmass")?,
                },
            })
        };
        // The bubble and dew points hold separate leased handles.
        let bubble = self.native(reference, name, pressure.0, c"Q", 0.0)?;
        let temperature_k = TemperatureK(bubble.get(c"T")?);
        let critical_pressure_pa = PressurePa(bubble.get(c"PCRIT")?);
        let liquid = phase(&bubble)?;
        let dew = self.native(reference, name, pressure.0, c"Q", 1.0)?;
        let vapor = phase(&dew)?;
        let endpoints = SaturationEndpoints {
            pressure_pa: pressure,
            temperature_k,
            critical_pressure_pa,
            liquid,
            vapor,
        };
        Ok(CondenserSaturation {
            endpoints,
            dew_temperature_k: if fluid == CondenserFluid::R410a {
                TemperatureK(dew.get(c"T")?)
            } else {
                endpoints.temperature_k
            },
        })
    }

    fn checked(&self, output: &CStr, value: f64) -> Result<f64> {
        if value.is_finite() && value.abs() < 1e90 {
            Ok(value)
        } else {
            let detail = self.global_string(c"errstring").unwrap_or_default();
            Err(Error::Property(format!(
                "CoolProp {}: {detail}",
                output.to_string_lossy()
            )))
        }
    }

    fn air_state(
        &self,
        p: PressurePa,
        key: &CStr,
        x: f64,
        moisture: &CStr,
        y: f64,
    ) -> Result<AirState> {
        exclusive(|| self.solve_air_state(p, key, x, moisture, y))
    }

    /// The body of [`Self::air_state`]; call through [`exclusive`].
    fn solve_air_state(
        &self,
        p: PressurePa,
        key: &CStr,
        x: f64,
        moisture: &CStr,
        y: f64,
    ) -> Result<AirState> {
        let input = |output| self.humid_property(output, p, (key, x), (moisture, y));
        let t = if key == c"T" { x } else { input(c"T")? };
        let w = if moisture == c"W" { y } else { input(c"W")? };
        if w < 0.0 || t <= 0.0 {
            return Err(Error::Property(
                "CoolProp returned invalid humid-air temperature or humidity ratio".into(),
            ));
        }
        // Convert to direct coordinates once. Reusing H or wet bulb here would
        // repeat the native inverse solve for every diagnostic.
        let property = |output| self.humid_property(output, p, (c"T", t), (c"W", w));
        let relative_humidity = if moisture == c"R" {
            y
        } else {
            match property(c"R") {
                Ok(value) => value,
                // HAPropsSI can reject R slightly above 1 when its saturated W
                // is converted back to vapor mole fraction or T is inverted.
                Err(error) => {
                    let saturated = self.humid_property(c"W", p, (c"T", t), (c"R", 1.0));
                    if saturated.is_ok_and(|w_sat| (w - w_sat).abs() <= 1e-9 * w_sat) {
                        1.0
                    } else {
                        return Err(error);
                    }
                }
            }
        };
        if !(-1e-9..=1.0 + 1e-9).contains(&relative_humidity) {
            return Err(Error::Unsupported(
                "CoolProp returned a supersaturated humid-air state".into(),
            ));
        }
        let dew_point_k = if w <= 0.0 {
            None
        } else {
            Some(TemperatureK(property(c"D")?))
        };
        Ok(AirState {
            temperature_k: TemperatureK(t),
            pressure_pa: p,
            humidity_ratio_kg_kgda: w,
            enthalpy_j_kgda: if key == c"H" { x } else { property(c"H")? },
            relative_humidity: relative_humidity.clamp(0.0, 1.0),
            dew_point_k,
            volume_m3_kgda: positive_native_air_property(c"V", property(c"V")?)?,
            cp_j_kgda_k: positive_native_air_property(c"C", property(c"C")?)?,
        })
    }

    /// Call through [`exclusive`] so an error and its diagnostic stay paired.
    fn humid_property(
        &self,
        output: &CStr,
        pressure: PressurePa,
        (key, value): (&CStr, f64),
        (moisture, humidity): (&CStr, f64),
    ) -> Result<f64> {
        // SAFETY: each key is a valid C string and the native call retains no pointers.
        self.checked(output, unsafe {
            (self.humid)(
                output.as_ptr(),
                c"P".as_ptr(),
                pressure.0,
                key.as_ptr(),
                value,
                moisture.as_ptr(),
                humidity,
            )
        })
    }
}

#[cfg(windows)]
fn load_library(path: &Path) -> std::result::Result<Library, libloading::Error> {
    use libloading::os::windows::{
        LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
        Library as WindowsLibrary,
    };

    // SAFETY: the selected library is trusted and its fully qualified path is
    // fixed. Give its accompanying runtime libraries precedence over system defaults.
    unsafe {
        WindowsLibrary::load_with_flags(
            path,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
        )
    }
    .map(Library::from)
}

#[cfg(not(windows))]
fn load_library(path: &Path) -> std::result::Result<Library, libloading::Error> {
    // SAFETY: the caller chose the trusted library identified by this absolute path.
    unsafe { Library::new(path) }
}

/// Windows reports ERROR_MOD_NOT_FOUND (126) both for a missing file and for a
/// missing dependency; the caller has already confirmed the file exists.
fn missing_dependency(error: &libloading::Error) -> bool {
    cfg!(windows)
        && error
            .source()
            .and_then(|source| source.downcast_ref::<std::io::Error>())
            .and_then(std::io::Error::raw_os_error)
            == Some(126)
}

fn positive_native_air_property(output: &CStr, value: f64) -> Result<f64> {
    if value <= 0.0 {
        return Err(Error::Property(format!(
            "CoolProp returned nonpositive humid-air {}",
            output.to_string_lossy()
        )));
    }
    Ok(value)
}

fn bounded_string(buffer: &[c_char]) -> Result<String> {
    let end = buffer.iter().position(|&byte| byte == 0).ok_or_else(|| {
        Error::Property("CoolProp string was not NUL-terminated within its buffer".into())
    })?;
    let bytes: Vec<_> = buffer[..end].iter().map(|&byte| byte as u8).collect();
    String::from_utf8(bytes)
        .map_err(|err| Error::Property(format!("CoolProp string encoding: {err}")))
}

fn missing_symbol(error: libloading::Error) -> Error {
    Error::Property(format!(
        "required CoolProp C ABI symbol is missing: {error}"
    ))
}

impl FluidProperties for CoolProp {
    fn provider_id(&self) -> FluidBackend {
        FluidBackend::CoolProp
    }
    fn version(&self) -> &str {
        &self.version
    }

    fn r134a_saturation(&self, pressure: PressurePa) -> Result<R134aSaturation> {
        self.condenser_saturation(CondenserFluid::R134a, pressure)
            .map(|state| state.endpoints)
    }

    fn condenser_saturation(
        &self,
        fluid: CondenserFluid,
        pressure: PressurePa,
    ) -> Result<CondenserSaturation> {
        positive("condenser refrigerant absolute pressure", pressure.0)?;
        let curve = match fluid {
            CondenserFluid::R134a => &self.curves[0],
            CondenserFluid::R32 => &self.curves[1],
            CondenserFluid::R410a => &self.curves[2],
        };
        curve.at(pressure, |p| self.solve_saturation(fluid, p))
    }

    fn flash(&self, name: &str, input: FluidInput) -> Result<FluidState> {
        input.validate()?;
        let reference = heos_fluid_reference(name)?;
        let fluid = CString::new(format!("HEOS::{reference}"))
            .map_err(|_| Error::Input("invalid NUL in fluid name".into()))?;
        let (p, key, value) = match input {
            FluidInput::Pt {
                pressure_pa,
                temperature_k,
            } => (pressure_pa, c"T", temperature_k.0),
            FluidInput::Ph {
                pressure_pa,
                enthalpy_j_kg,
            } => (pressure_pa, c"Hmass", enthalpy_j_kg.0),
            FluidInput::Ps {
                pressure_pa,
                entropy_j_kgk,
            } => (pressure_pa, c"Smass", entropy_j_kgk),
            FluidInput::Pq {
                pressure_pa,
                molar_quality,
            } => (pressure_pa, c"Q", molar_quality),
        };
        let direct = match input {
            FluidInput::Ph { enthalpy_j_kg, .. } => {
                self.single_phase_ph(&reference, &fluid, p, enthalpy_j_kg.0)
            }
            _ => None,
        };
        let solved = match direct {
            Some(solved) => solved,
            None => self.native(&reference, &fluid, p.0, key, value)?,
        };
        let mut phase = solved.phase(name)?;
        let mut endpoint = None;
        let molar_quality = if phase == Phase::TwoPhase {
            let quality = solved.get(c"Q")?;
            if (0.0..=1.0).contains(&quality) {
                Some(quality)
            } else if matches!(input, FluidInput::Ph { .. } | FluidInput::Ps { .. })
                && (-HEOS_QUALITY_ENDPOINT_TOLERANCE..=1.0 + HEOS_QUALITY_ENDPOINT_TOLERANCE)
                    .contains(&quality)
            {
                // Use the limit from the actual side of the dome. Retain the
                // caller's enthalpy or entropy coordinate for the balance.
                let q = quality.clamp(0.0, 1.0);
                endpoint = Some(q);
                phase = if q == 0.0 { Phase::Liquid } else { Phase::Gas };
                None
            } else {
                return Err(Error::Property(format!(
                    "CoolProp returned out-of-range vapor quality {quality} for {name}"
                )));
            }
        } else {
            None
        };
        let state = match endpoint {
            Some(q) => self.native(&reference, &fluid, p.0, c"Q", q)?,
            None => solved,
        };
        // Return the input coordinate itself rather than its iterated read-back.
        let property = |output: &CStr| {
            if output == key {
                Ok(value)
            } else {
                state.get(output)
            }
        };
        let transport = if matches!(phase, Phase::TwoPhase | Phase::CriticalPoint) {
            None
        } else {
            Some(Transport {
                viscosity_pa_s: property(c"VISCOSITY")?,
                conductivity_w_mk: property(c"CONDUCTIVITY")?,
                cp_j_kgk: property(c"Cpmass")?,
            })
        };
        Ok(FluidState {
            pressure_pa: p,
            temperature_k: TemperatureK(property(c"T")?),
            enthalpy_j_kg: EnthalpyJKg(property(c"Hmass")?),
            entropy_j_kgk: property(c"Smass")?,
            density_kg_m3: property(c"Dmass")?,
            phase,
            molar_quality,
            transport,
        })
    }
}

/// Validate an HEOS pure fluid, predefined blend, or explicit mole-fraction mixture.
pub fn heos_fluid_reference(input: &str) -> Result<String> {
    let input = input.trim();
    let name = input.strip_prefix("HEOS::").unwrap_or(input).trim();
    if name.is_empty() {
        return Err(Error::Input("Enter a refrigerant name.".into()));
    }
    if name.contains("::") {
        return Err(Error::Unsupported(
            "Select an HEOS refrigerant or mixture.".into(),
        ));
    }
    let valid_component = |component: &str| {
        !component.is_empty()
            && component
                .chars()
                .all(|ch| !ch.is_control() && !matches!(ch, '[' | ']' | '&' | ':' | '|'))
    };
    if !name.contains(['[', ']', '&']) {
        if !valid_component(name) {
            return Err(Error::Input("Invalid HEOS refrigerant name.".into()));
        }
        return Ok(name.to_owned());
    }

    let invalid =
        || Error::Input("Enter a mixture as R32[0.7]&R125[0.3] using mole fractions.".into());
    let mut components = BTreeMap::new();
    let mut parts = Vec::new();
    let mut sum = 0.0;
    for part in name.split('&') {
        let (component, fraction) = part.trim().split_once('[').ok_or_else(invalid)?;
        let component = component.trim();
        if !valid_component(component) || component.to_ascii_lowercase().ends_with(".mix") {
            return Err(invalid());
        }
        let fraction = fraction
            .strip_suffix(']')
            .and_then(|value| value.trim().parse::<f64>().ok())
            .filter(|value| *value > 0.0 && *value < 1.0)
            .ok_or_else(invalid)?;
        if components
            .insert(component.to_ascii_lowercase(), ())
            .is_some()
        {
            return Err(Error::Input(format!(
                "Duplicate mixture component {component}."
            )));
        }
        sum += fraction;
        parts.push((component, fraction));
    }
    if parts.len() < 2 || (sum - 1.0_f64).abs() > 1e-6 {
        return Err(Error::Input("Blend mole fractions must add to 1.0.".into()));
    }
    Ok(parts
        .iter()
        .map(|(component, fraction)| format!("{component}[{}]", fraction / sum))
        .collect::<Vec<_>>()
        .join("&"))
}

impl AirProperties for CoolProp {
    fn provider_id(&self) -> AirBackend {
        AirBackend::CoolProp
    }
    fn version(&self) -> &str {
        &self.version
    }

    fn at_temperature(
        &self,
        p: PressurePa,
        t: TemperatureK,
        humidity: HumidityInput,
    ) -> Result<AirState> {
        positive("air pressure", p.0)?;
        positive("air temperature", t.0)?;
        validate_humidity(t, humidity)?;
        let (key, value) = match humidity {
            HumidityInput::RelativeHumidity(x) => (c"R", x),
            HumidityInput::HumidityRatio(x) => (c"W", x),
            HumidityInput::DewPointK(x) => (c"D", x.0),
            HumidityInput::WetBulbK(x) => (c"B", x.0),
        };
        self.air_state(p, c"T", t.0, key, value)
    }

    fn at_enthalpy(&self, p: PressurePa, h: f64, w: f64) -> Result<AirState> {
        positive("air pressure", p.0)?;
        finite("air enthalpy", h)?;
        nonnegative("humidity ratio", w)?;
        self.air_state(p, c"H", h, c"W", w)
    }

    fn transport(&self, state: AirState) -> Result<AirTransport> {
        positive("air absolute pressure", state.pressure_pa.0)?;
        positive("air temperature", state.temperature_k.0)?;
        nonnegative("humidity ratio", state.humidity_ratio_kg_kgda)?;
        exclusive(|| {
            let property = |output| {
                self.humid_property(
                    output,
                    state.pressure_pa,
                    (c"T", state.temperature_k.0),
                    (c"W", state.humidity_ratio_kg_kgda),
                )
                .and_then(|value| positive_native_air_property(output, value))
            };
            Ok(AirTransport {
                viscosity_pa_s: property(c"M")?,
                conductivity_w_mk: property(c"K")?,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytical_validates_pure_and_mixture_references() {
        assert_eq!(heos_fluid_reference(" R410A.mix ").unwrap(), "R410A.mix");
        assert_eq!(
            heos_fluid_reference("HEOS::R32[.7] & R125[0.3]").unwrap(),
            "R32[0.7]&R125[0.3]"
        );
        for reference in [
            "REFPROP::R32",
            "R32[0.7]&R125",
            "R32[0.7]&R32[0.3]",
            "R32[0.7]&R125[0.4]",
            "R32[1]",
            "R32[NaN]&R125[0.3]",
        ] {
            assert!(heos_fluid_reference(reference).is_err(), "{reference}");
        }
    }

    #[test]
    #[ignore = "requires a native CoolProp shared library set in THERMOCOIL_COOLPROP"]
    fn analytical_native_refrigerant_and_mixture_references() {
        let path = std::env::var_os("THERMOCOIL_COOLPROP").expect("native CoolProp path");
        let provider = CoolProp::open(Path::new(&path)).unwrap();
        for name in ["R32", "R410A"] {
            let state = provider
                .flash(
                    name,
                    FluidInput::Pq {
                        pressure_pa: PressurePa(1_055_000.0),
                        molar_quality: 0.2,
                    },
                )
                .unwrap();
            assert_eq!(state.phase, Phase::TwoPhase);
            assert!((state.molar_quality.unwrap() - 0.2).abs() < 1e-8);
        }
        assert!(
            provider
                .predefined_mixtures()
                .unwrap()
                .contains(&"R410A.mix".into())
        );
        let input = FluidInput::Pt {
            pressure_pa: PressurePa(101_325.0),
            temperature_k: TemperatureK(300.0),
        };
        for fluid in ["R410A.mix", "R32[0.697615]&R125[0.302385]"] {
            let state = provider.flash(fluid, input).unwrap();
            assert_eq!(state.phase, Phase::Gas);
            // CoolProp High-Level Interface, user-defined mixtures example.
            assert!((state.density_kg_m3 - 2.986_885_754).abs() < 1e-5);
            for recovery in [
                FluidInput::Ph {
                    pressure_pa: state.pressure_pa,
                    enthalpy_j_kg: state.enthalpy_j_kg,
                },
                FluidInput::Ps {
                    pressure_pa: state.pressure_pa,
                    entropy_j_kgk: state.entropy_j_kgk,
                },
            ] {
                let recovered = provider.flash(fluid, recovery).unwrap();
                assert!((recovered.temperature_k.0 - state.temperature_k.0).abs() < 1e-6);
            }
        }
        // Compressor discharge above the critical temperature (about 71.3 °C)
        // but below the critical pressure is single-phase vapor. CoolProp
        // labels it "supercritical_gas". The coil models need it as gas, and
        // the P-H recovery used along the path must agree.
        for pressure in [101_325.0, 3.1e6] {
            let hot = provider
                .flash(
                    "R410A",
                    FluidInput::Pt {
                        pressure_pa: PressurePa(pressure),
                        temperature_k: TemperatureK(353.15),
                    },
                )
                .unwrap();
            assert_eq!(hot.phase, Phase::Gas);
            let again = provider
                .flash(
                    "R410A",
                    FluidInput::Ph {
                        pressure_pa: hot.pressure_pa,
                        enthalpy_j_kg: hot.enthalpy_j_kg,
                    },
                )
                .unwrap();
            assert_eq!(again.phase, Phase::Gas);
        }
    }

    #[test]
    #[ignore = "requires a native CoolProp shared library set in THERMOCOIL_COOLPROP"]
    fn analytical_native_cached_states_match_high_level_props() {
        // Analytical consistency: one AbstractState solve must reproduce what
        // PropsSI repeats per output, for single-phase and saturated states.
        let path = std::env::var_os("THERMOCOIL_COOLPROP").expect("native CoolProp path");
        let provider = CoolProp::open(Path::new(&path)).unwrap();
        assert!(provider.low_level.is_some());
        let props = |output: &CStr, key: &CStr, value: f64, pressure: f64, fluid: &CStr| {
            exclusive(|| {
                // SAFETY: NUL-terminated constants; only scalars cross the ABI.
                Ok(unsafe {
                    (provider.props)(
                        output.as_ptr(),
                        c"P".as_ptr(),
                        pressure,
                        key.as_ptr(),
                        value,
                        fluid.as_ptr(),
                    )
                })
            })
            .unwrap()
        };
        let close = |a: f64, b: f64| (a - b).abs() <= 1e-9 * b.abs();
        let vapor = FluidInput::Pt {
            pressure_pa: PressurePa(3.2e6),
            temperature_k: TemperatureK(353.15),
        };
        let liquid = FluidInput::Pt {
            pressure_pa: PressurePa(3.2e6),
            temperature_k: TemperatureK(313.15),
        };
        for input in [vapor, liquid] {
            let state = provider.flash("R410A", input).unwrap();
            let FluidInput::Pt { temperature_k, .. } = input else {
                unreachable!()
            };
            let reference = |output| props(output, c"T", temperature_k.0, 3.2e6, c"HEOS::R410A");
            assert!(close(state.enthalpy_j_kg.0, reference(c"Hmass")));
            assert!(close(state.density_kg_m3, reference(c"Dmass")));
            assert!(close(state.entropy_j_kgk, reference(c"Smass")));
            let transport = state.transport.unwrap();
            assert!(close(transport.viscosity_pa_s, reference(c"VISCOSITY")));
            assert!(close(
                transport.conductivity_w_mk,
                reference(c"CONDUCTIVITY")
            ));
            assert!(close(transport.cp_j_kgk, reference(c"Cpmass")));
        }
        let saturation = provider
            .condenser_saturation(CondenserFluid::R410a, PressurePa(3.2e6))
            .unwrap();
        let at = |output, q| props(output, c"Q", q, 3.2e6, c"HEOS::R410A");
        assert!(close(saturation.endpoints.temperature_k.0, at(c"T", 0.0)));
        assert!(close(saturation.dew_temperature_k.0, at(c"T", 1.0)));
        assert!(close(
            saturation.endpoints.liquid.density_kg_m3,
            at(c"Dmass", 0.0)
        ));
        assert!(close(
            saturation.endpoints.vapor.enthalpy_j_kg.0,
            at(c"Hmass", 1.0)
        ));
        assert!(close(
            saturation.endpoints.vapor.transport.conductivity_w_mk,
            at(c"CONDUCTIVITY", 1.0)
        ));
        // Mixtures given by mole fraction keep the high-level path.
        assert!(
            provider
                .flash("R32[0.697615]&R125[0.302385]", vapor)
                .is_ok()
        );
    }

    #[test]
    #[ignore = "requires a native CoolProp shared library set in THERMOCOIL_COOLPROP"]
    fn analytical_native_saturation_curves_match_direct_solves() {
        // Analytical consistency of the interpolation with the solves behind it.
        let path = std::env::var_os("THERMOCOIL_COOLPROP").expect("native CoolProp path");
        let provider = CoolProp::open(Path::new(&path)).unwrap();
        for fluid in [
            CondenserFluid::R134a,
            CondenserFluid::R32,
            CondenserFluid::R410a,
        ] {
            let mut p = 101_000.0;
            let mut worst = [0.0_f64; 3];
            while p < 3.9e6 {
                // CoolProp has no R32 conductivity below about 185 kPa (−39 °C).
                let Ok(b) = provider.solve_saturation(fluid, PressurePa(p)) else {
                    assert!(
                        fluid == CondenserFluid::R32 && p < 190_000.0,
                        "{fluid:?} {p}"
                    );
                    p *= 1.017;
                    continue;
                };
                let a = provider.condenser_saturation(fluid, PressurePa(p)).unwrap();
                let latent = b.endpoints.vapor.enthalpy_j_kg.0 - b.endpoints.liquid.enthalpy_j_kg.0;
                for (a, b) in [
                    (a.endpoints.liquid, b.endpoints.liquid),
                    (a.endpoints.vapor, b.endpoints.vapor),
                ] {
                    let relative = |a: f64, b: f64| (a / b - 1.0).abs();
                    let h = (a.enthalpy_j_kg.0 - b.enthalpy_j_kg.0).abs() / latent;
                    worst[0] = worst[0].max(h);
                    worst[1] = worst[1].max(relative(a.density_kg_m3, b.density_kg_m3));
                    let (s, t) = (a.transport, b.transport);
                    worst[2] = worst[2]
                        .max(relative(s.viscosity_pa_s, t.viscosity_pa_s))
                        .max(relative(s.conductivity_w_mk, t.conductivity_w_mk))
                        .max(relative(s.cp_j_kgk, t.cp_j_kgk));
                }
                let dt = a.endpoints.temperature_k.0 - b.endpoints.temperature_k.0;
                assert!(dt.abs() < 1e-7, "{fluid:?} bubble point {dt} K at {p} Pa");
                p *= 1.017;
            }
            println!("{fluid:?}: enthalpy, density, transport deviation {worst:?}");
            assert!(
                worst[0] < 1e-9 && worst[1] < 1e-8 && worst[2] < 1e-6,
                "{worst:?}"
            );
        }
    }

    #[test]
    #[ignore = "requires a native CoolProp shared library set in THERMOCOIL_COOLPROP"]
    fn analytical_native_single_phase_enthalpy_solve_matches_coolprop() {
        // Analytical consistency: the Newton P–h solve against CoolProp's own,
        // from next to saturation to far from it, and its hand-back inside the
        // boundary margin and near the critical pressure.
        let path = std::env::var_os("THERMOCOIL_COOLPROP").expect("native CoolProp path");
        let provider = CoolProp::open(Path::new(&path)).unwrap();
        for (kind, reference, name) in [
            (CondenserFluid::R410a, "R410A", c"HEOS::R410A"),
            (CondenserFluid::R32, "R32", c"HEOS::R32"),
            (CondenserFluid::R134a, "R134a", c"HEOS::R134a"),
        ] {
            let solve =
                |p: f64, h: f64| provider.single_phase_ph(reference, name, PressurePa(p), h);
            for p in [0.6e6, 1.5e6, 2.45e6, 3.15e6] {
                let ends = provider
                    .condenser_saturation(kind, PressurePa(p))
                    .unwrap()
                    .endpoints;
                let (bubble, dew) = (ends.liquid.enthalpy_j_kg.0, ends.vapor.enthalpy_j_kg.0);
                for offset in [60.0, 500.0, 5e3, 2e4, 4.5e4] {
                    for h in [dew + offset, bubble - offset] {
                        let state = solve(p, h).unwrap_or_else(|| panic!("{reference} {p} {h}"));
                        let own = provider.native(reference, name, p, c"Hmass", h).unwrap();
                        assert!((state.get(c"T").unwrap() - own.get(c"T").unwrap()).abs() < 1e-6);
                        for output in [c"Dmass", c"Smass", c"VISCOSITY", c"CONDUCTIVITY", c"Cpmass"]
                        {
                            let (a, b) = (state.get(output).unwrap(), own.get(output).unwrap());
                            assert!((a / b - 1.0).abs() < 1e-6, "{reference} {p} {h} {output:?}");
                        }
                    }
                }
                assert!(solve(p, dew + 10.0).is_none() && solve(p, bubble - 10.0).is_none());
                assert!(solve(p, 0.5 * (bubble + dew)).is_none());
            }
            let critical = provider
                .condenser_saturation(kind, PressurePa(2.45e6))
                .unwrap()
                .endpoints
                .critical_pressure_pa
                .0;
            assert!(solve(0.95 * critical, 5.0e5).is_none());
        }
        let water = provider.single_phase_ph("Water", c"HEOS::Water", PressurePa(2e5), 1e5);
        assert!(water.is_none());
    }

    #[test]
    #[ignore = "requires a native CoolProp shared library set in THERMOCOIL_COOLPROP"]
    fn published_r410a_liquid_transport_is_close_to_nist_measurements() {
        // McLinden, Laesecke, Lemmon, Magee and Perkins (2002), report
        // ARTI-21CR/605-50010-01, https://doi.org/10.2172/808634. Table 9 gives
        // the thermal conductivity: kelvin and W/(m·K) at the lowest pressure
        // of each liquid isotherm, next to saturation.
        let conductivity: [(f64, &[f64]); 3] = [
            (
                2.18e6,
                &[
                    300.687, 0.090_20, 300.820, 0.088_54, 300.969, 0.088_24, 301.292, 0.088_80,
                ],
            ),
            (
                2.82e6,
                &[
                    316.105, 0.074_80, 316.265, 0.075_12, 316.457, 0.074_75, 316.634, 0.074_35,
                    316.780, 0.074_76,
                ],
            ),
            (
                3.73e6,
                &[
                    330.836, 0.065_15, 330.847, 0.065_04, 330.978, 0.066_00, 330.962, 0.066_43,
                    331.110, 0.066_34, 331.109, 0.066_72, 331.265, 0.066_25, 331.277, 0.066_16,
                    331.434, 0.066_47, 331.444, 0.066_50,
                ],
            ),
        ];
        let path = std::env::var_os("THERMOCOIL_COOLPROP").expect("native CoolProp path");
        let provider = CoolProp::open(Path::new(&path)).unwrap();
        for (pressure, readings) in conductivity {
            let error = |&[temperature, measured]: &[f64; 2]| {
                let state = FluidInput::Pt {
                    pressure_pa: PressurePa(pressure),
                    temperature_k: TemperatureK(temperature),
                };
                let liquid = provider.flash("R410A", state).unwrap();
                assert_eq!(liquid.phase, Phase::Liquid);
                liquid.transport.unwrap().conductivity_w_mk / measured - 1.0
            };
            let errors: Vec<_> = readings.as_chunks::<2>().0.iter().map(error).collect();
            let mean = errors.iter().sum::<f64>() / errors.len() as f64;
            assert!((-0.045..0.015).contains(&mean), "{pressure} Pa: {mean}");
            assert!(errors.iter().all(|e| e.abs() < 0.06), "{errors:?}");
        }
        // Table 14: viscosity of the saturated liquid (mPa·s), each the mean of
        // four readings.
        for (temperature, measured) in [
            (295.13, 0.126_65),
            (300.13, 0.119_28),
            (305.06, 0.111_43),
            (310.08, 0.103_20),
            (315.18, 0.095_70),
            (320.08, 0.088_23),
        ] {
            let calculated = exclusive(|| {
                // SAFETY: NUL-terminated constants; only scalars cross the ABI.
                Ok(unsafe {
                    (provider.props)(
                        c"VISCOSITY".as_ptr(),
                        c"T".as_ptr(),
                        temperature,
                        c"Q".as_ptr(),
                        0.0,
                        c"HEOS::R410A".as_ptr(),
                    )
                })
            })
            .unwrap();
            let error = 1000.0 * calculated / measured - 1.0;
            assert!((-0.03..0.0).contains(&error), "{temperature} K: {error}");
        }
    }

    #[test]
    #[ignore = "requires a native CoolProp shared library set in THERMOCOIL_COOLPROP"]
    fn analytical_native_parallel_flashes_match_serial_and_phase_si() {
        // Analytical consistency: leased states on several threads must give
        // the serial values bit for bit, and their phase must match PhaseSI.
        let path = std::env::var_os("THERMOCOIL_COOLPROP").expect("native CoolProp path");
        let provider = CoolProp::open(Path::new(&path)).unwrap();
        let mut inputs = Vec::new();
        for pressure in [1.0e6, 2.45e6, 3.2e6, 4.6e6, 5.2e6] {
            for t in [263.15, 293.15, 313.15, 333.15, 353.15, 373.15] {
                inputs.push(FluidInput::Pt {
                    pressure_pa: PressurePa(pressure),
                    temperature_k: TemperatureK(t),
                });
            }
            for h in [2.0e5, 2.6e5, 3.4e5, 4.2e5, 4.6e5] {
                inputs.push(FluidInput::Ph {
                    pressure_pa: PressurePa(pressure),
                    enthalpy_j_kg: EnthalpyJKg(h),
                });
            }
        }
        let flash = |input: FluidInput| provider.flash("R410A", input).map_err(|e| e.to_string());
        let serial: Vec<_> = inputs.iter().map(|&input| flash(input)).collect();
        let bits = |state: &std::result::Result<FluidState, String>| match state {
            Ok(s) => format!(
                "{:?} {} {} {} {} {:?} {:?}",
                s.phase,
                s.temperature_k.0.to_bits(),
                s.enthalpy_j_kg.0.to_bits(),
                s.entropy_j_kgk.to_bits(),
                s.density_kg_m3.to_bits(),
                s.molar_quality.map(f64::to_bits),
                s.transport.map(|t| t.viscosity_pa_s.to_bits()),
            ),
            Err(e) => e.clone(),
        };
        std::thread::scope(|scope| {
            let workers: Vec<_> = (0..8)
                .map(|offset| {
                    let inputs = &inputs;
                    scope.spawn(move || {
                        (0..20)
                            .flat_map(|_| 0..inputs.len())
                            .map(|i| (i + offset) % inputs.len())
                            .map(|i| (i, flash(inputs[i])))
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            for worker in workers {
                for (i, state) in worker.join().unwrap() {
                    assert_eq!(bits(&state), bits(&serial[i]), "{:?}", inputs[i]);
                }
            }
        });
        for (input, state) in inputs.iter().zip(&serial) {
            let (pressure, key, value) = match *input {
                FluidInput::Pt {
                    pressure_pa,
                    temperature_k,
                } => (pressure_pa.0, c"T", temperature_k.0),
                FluidInput::Ph {
                    pressure_pa,
                    enthalpy_j_kg,
                } => (pressure_pa.0, c"Hmass", enthalpy_j_kg.0),
                _ => unreachable!(),
            };
            let mut label = [0 as c_char; 96];
            let ok = exclusive(|| {
                // SAFETY: NUL-terminated constants and a writable label buffer.
                Ok(unsafe {
                    (provider.phase)(
                        c"P".as_ptr(),
                        pressure,
                        key.as_ptr(),
                        value,
                        c"HEOS::R410A".as_ptr(),
                        label.as_mut_ptr(),
                        label.len() as c_int,
                    )
                })
            })
            .unwrap();
            let expected = phase_from_label(&bounded_string(&label).unwrap()).filter(|_| ok > 0);
            match (state, expected) {
                (Ok(state), Some(phase)) => assert!(
                    state.phase == phase
                        || state.molar_quality.is_none() && phase == Phase::TwoPhase,
                    "{input:?}: {:?} vs PhaseSI {phase:?}",
                    state.phase
                ),
                (Err(_), None) => {}
                (state, expected) => panic!("{input:?}: {state:?} vs PhaseSI {expected:?}"),
            }
        }
    }

    /// Regression for the exit hang of 2026-12-06. Worker threads that raised
    /// CoolProp errors and called `HAPropsSI`, then exited, could fault in
    /// CoolProp's `thread_local` destructors. The fault left winpthreads' key
    /// lock read-held, and the process then waited for ever in `ExitProcess`.
    /// The churn below runs in a child process, which must exit on its own.
    /// Before the fix it hung in 3 of 3 runs of a similar churn.
    #[test]
    #[ignore = "requires a native CoolProp shared library set in THERMOCOIL_COOLPROP"]
    fn analytical_native_worker_threads_leave_process_exit_unblocked() {
        const CHILD: &str = "THERMOCOIL_EXIT_CHURN_CHILD";
        let path = std::env::var_os("THERMOCOIL_COOLPROP").expect("native CoolProp path");
        if std::env::var_os(CHILD).is_some() {
            let provider = CoolProp::open(Path::new(&path)).unwrap();
            for _ in 0..24 {
                std::thread::scope(|scope| {
                    for k in 0..16 {
                        let provider = &provider;
                        scope.spawn(move || {
                            for i in 0..60 {
                                let pressure_pa =
                                    PressurePa(1.0e6 + 2.0e4 * ((i + k) % 100) as f64);
                                // An enthalpy far out of range makes CoolProp
                                // throw inside the call; the rest succeed.
                                let enthalpy_j_kg =
                                    EnthalpyJKg(if i % 5 == 0 { -9.0e9 } else { 4.0e5 });
                                let _ = provider.flash(
                                    "R410A",
                                    FluidInput::Ph {
                                        pressure_pa,
                                        enthalpy_j_kg,
                                    },
                                );
                                if i % 20 == 0 {
                                    provider
                                        .at_temperature(
                                            PressurePa(101_325.0),
                                            TemperatureK(300.0 + (i % 10) as f64),
                                            HumidityInput::RelativeHumidity(0.5),
                                        )
                                        .unwrap();
                                }
                            }
                        });
                    }
                });
            }
            return;
        }
        let name = format!(
            "{}::analytical_native_worker_threads_leave_process_exit_unblocked",
            module_path!().split_once("::").map_or("", |(_, path)| path)
        );
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                name.as_str(),
                "--exact",
                "--include-ignored",
                "--test-threads=1",
            ])
            .env(CHILD, "1")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if std::time::Instant::now() > deadline {
                let _ = child.kill();
                panic!("the child process did not exit within 180 s after its CoolProp work");
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        };
        assert!(status.success(), "child process failed: {status}");
    }

    #[test]
    #[ignore = "requires a native CoolProp shared library set in THERMOCOIL_COOLPROP"]
    fn analytical_native_flash_and_air() {
        let path = std::env::var_os("THERMOCOIL_COOLPROP").expect("native CoolProp path");
        let provider = CoolProp::open(Path::new(&path)).unwrap();
        assert!(
            provider
                .fluids()
                .unwrap()
                .iter()
                .any(|name| name == "R134a")
        );
        let p = PressurePa(300_000.0);
        let state = provider
            .flash(
                "Water",
                FluidInput::Pt {
                    pressure_pa: p,
                    temperature_k: TemperatureK(300.0),
                },
            )
            .unwrap();
        assert_eq!(state.phase, Phase::Liquid);
        assert!((state.density_kg_m3 - 996.65).abs() < 0.1);
        let saturated = provider
            .flash(
                "R134a",
                FluidInput::Pq {
                    pressure_pa: p,
                    molar_quality: 0.5,
                },
            )
            .unwrap();
        assert_eq!(saturated.molar_quality, Some(0.5));
        assert!(saturated.transport.is_none());
        let sat = provider.r134a_saturation(PressurePa(1_020_000.0)).unwrap();
        let tabulated = crate::R134aSaturationTable
            .r134a_saturation(sat.pressure_pa)
            .unwrap();
        assert!((sat.temperature_k.0 - tabulated.temperature_k.0).abs() < 0.001);
        assert!(
            (sat.liquid.transport.viscosity_pa_s - tabulated.liquid.transport.viscosity_pa_s).abs()
                < 1e-8
        );
        for (endpoint, offset, phase) in [
            (sat.liquid, -1e-5, Phase::Liquid),
            (sat.vapor, 1e-5, Phase::Gas),
        ] {
            let target = EnthalpyJKg(endpoint.enthalpy_j_kg.0 + offset);
            let state = provider
                .flash(
                    "R134a",
                    FluidInput::Ph {
                        pressure_pa: sat.pressure_pa,
                        enthalpy_j_kg: target,
                    },
                )
                .unwrap();
            assert_eq!(state.phase, phase);
            assert_eq!(state.molar_quality, None);
            assert!((state.enthalpy_j_kg.0 - target.0).abs() < 1e-8);
            assert!((state.density_kg_m3 - endpoint.density_kg_m3).abs() < 1e-6);
            assert!(state.transport.is_some());
        }
        // Published CoolProp sample coordinates and dry-air enthalpy.
        let pressure = PressurePa(101_325.0);
        let temperature = TemperatureK(298.15);
        let air = provider
            .at_temperature(pressure, temperature, HumidityInput::RelativeHumidity(0.5))
            .unwrap();
        assert!((air.humidity_ratio_kg_kgda - 0.0099257).abs() < 1e-6);
        assert!((air.enthalpy_j_kgda - 50_423.450_4).abs() < 0.1);
        let transport = provider.transport(air).unwrap();
        assert!((1.8e-5..1.9e-5).contains(&transport.viscosity_pa_s));
        assert!((0.025..0.028).contains(&transport.conductivity_w_mk));

        let recovered = provider
            .at_enthalpy(pressure, air.enthalpy_j_kgda, air.humidity_ratio_kg_kgda)
            .unwrap();
        assert!((recovered.temperature_k.0 - temperature.0).abs() < 1e-7);
        assert!((recovered.relative_humidity - 0.5).abs() < 1e-8);
        assert!((recovered.volume_m3_kgda - air.volume_m3_kgda).abs() < 1e-8);
        assert!((recovered.cp_j_kgda_k - air.cp_j_kgda_k).abs() < 1e-5);

        let wet_bulb = TemperatureK(
            exclusive(|| {
                provider.humid_property(c"B", pressure, (c"T", temperature.0), (c"R", 0.5))
            })
            .unwrap(),
        );
        for humidity in [
            HumidityInput::HumidityRatio(air.humidity_ratio_kg_kgda),
            HumidityInput::DewPointK(air.dew_point_k.unwrap()),
            HumidityInput::WetBulbK(wet_bulb),
        ] {
            let state = provider
                .at_temperature(pressure, temperature, humidity)
                .unwrap();
            assert!((state.humidity_ratio_kg_kgda - air.humidity_ratio_kg_kgda).abs() < 1e-8);
        }
        let dry = provider
            .at_temperature(pressure, temperature, HumidityInput::RelativeHumidity(0.0))
            .unwrap();
        assert_eq!(dry.humidity_ratio_kg_kgda, 0.0);
        assert_eq!(dry.dew_point_k, None);
        for celsius in [0.0, 10.0, 25.0, 45.0, 60.0] {
            let t = TemperatureK::from_celsius(celsius);
            let saturated = provider
                .at_temperature(pressure, t, HumidityInput::RelativeHumidity(1.0))
                .unwrap();
            let recovered = provider
                .at_enthalpy(
                    pressure,
                    saturated.enthalpy_j_kgda,
                    saturated.humidity_ratio_kg_kgda,
                )
                .unwrap();
            assert!((recovered.temperature_k.0 - t.0).abs() < 1e-7);
            assert!((recovered.relative_humidity - 1.0).abs() < 1e-8);
        }
        assert!(matches!(
            provider.at_temperature(pressure, temperature, HumidityInput::HumidityRatio(0.03)),
            Err(Error::Unsupported(_) | Error::Property(_))
        ));
        assert!(matches!(
            provider.flash(
                "INVALID_FLUID",
                FluidInput::Pt {
                    pressure_pa: p,
                    temperature_k: temperature
                }
            ),
            Err(Error::Property(_))
        ));
        drop(provider);
        assert!(
            CoolProp::open(Path::new(&path))
                .unwrap()
                .transport(air)
                .is_ok()
        );
    }
}
