//! `dlltool` stand-in for Windows GNU hosts that have only rustup's bundled
//! linker and no MinGW assembler.
//!
//! rustc calls `dlltool -d <def> -D <dll> -l <lib> ...` to build import
//! libraries for `raw-dylib` crates such as windows-sys. GNU dlltool needs `as`
//! for that step. This shim writes the library with `lld-link /lib` instead,
//! which produces short (MSVC-format) import members. GNU ld 2.44 places their
//! import descriptors after the descriptor terminator, so the loader never binds
//! them and the first call jumps into `.idata`. Link with LLD when this shim is
//! used; `tools/windows-gnu-env.ps1` sets both up.

use std::{
    env, fs,
    path::PathBuf,
    process::{Command, ExitCode},
};

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let arg = |key: &str| {
        args.windows(2)
            .find(|pair| pair[0] == key)
            .unwrap_or_else(|| panic!("missing {key}"))[1]
            .clone()
    };
    let def = PathBuf::from(arg("-d"));
    let lib = PathBuf::from(arg("-l"));
    let dll = arg("-D");
    let body = fs::read_to_string(&def).expect("read definition");
    let def = if body
        .lines()
        .any(|line| line.trim_start().starts_with("LIBRARY "))
    {
        def
    } else {
        let tagged = def.with_extension("llvm.def");
        fs::write(&tagged, format!("LIBRARY {}\n{body}", dll.to_string_lossy()))
            .expect("write tagged definition");
        tagged
    };
    let flag = |kind: &str, path: &std::path::Path| {
        let mut value = std::ffi::OsString::from(kind);
        value.push(path);
        value
    };
    let linker = env::var_os("THERMOCOIL_LLD_LINK").expect("THERMOCOIL_LLD_LINK names lld-link");
    let status = Command::new(linker)
        .args(["/lib", "/machine:x64"])
        .arg(flag("/def:", &def))
        .arg(flag("/out:", &lib))
        .status()
        .expect("launch lld-link");
    ExitCode::from(status.code().unwrap_or(1) as u8)
}
