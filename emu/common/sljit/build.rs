//! Compile `src/shim.c` (which includes `3rdparty/sljit/sljit_src/sljitLir.c`)
//! into a static archive without external build-script crates.

use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let sljit_src = manifest_dir.join("../../../3rdparty/sljit/sljit_src");
    let shim_c = manifest_dir.join("src/shim.c");
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());

    assert!(
        sljit_src.join("sljitLir.c").is_file(),
        "3rdparty/sljit is missing: run git submodule update --init 3rdparty/sljit"
    );
    // `sljitLir.c` includes the files of each architecture, so the complete directory counts.
    println!("cargo:rerun-if-changed={}", shim_c.display());
    println!("cargo:rerun-if-changed={}", sljit_src.display());

    let target = env::var("TARGET").unwrap();
    let host = env::var("HOST").unwrap();
    let cc = pick_cc(&target, &host);
    let ar = pick_ar(&target, &host, &cc[0]);

    let obj = out_dir.join("sljit_shim.o");
    let lib = out_dir.join("libsljit_shim.a");

    let mut cmd = Command::new(&cc[0]);
    cmd.args(&cc[1..])
        .arg("-O2")
        .arg("-fPIC")
        .arg("-fno-strict-aliasing")
        .arg("-I")
        .arg(&sljit_src)
        .arg("-DSLJIT_EXECUTABLE_ALLOCATOR=0")
        .arg("-DSLJIT_SINGLE_THREADED=1")
        .arg("-DSLJIT_UTIL_STACK=0")
        .arg("-DSLJIT_VERBOSE=0")
        .arg("-DSLJIT_DEBUG=0")
        .arg("-DSLJIT_STD_MACROS_DEFINED=1");

    if env::var("PROFILE").as_deref() == Ok("debug") {
        cmd.arg("-DSLJIT_ARGUMENT_CHECKS=1");
    } else {
        cmd.arg("-DSLJIT_ARGUMENT_CHECKS=0");
    }

    let status = cmd
        .arg("-c")
        .arg(&shim_c)
        .arg("-o")
        .arg(&obj)
        .status()
        .unwrap_or_else(|e| panic!("failed to invoke C compiler {cc:?}: {e}"));
    assert!(status.success(), "C compiler {cc:?} failed compiling sljit");

    let _ = std::fs::remove_file(&lib);
    let status = Command::new(&ar)
        .arg("rcs")
        .arg(&lib)
        .arg(&obj)
        .status()
        .unwrap_or_else(|e| panic!("failed to invoke archiver '{ar}': {e}"));
    assert!(
        status.success(),
        "archiver '{ar}' failed building libsljit_shim.a"
    );

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=sljit_shim");
}

/// A variable of the environment. A change of it builds the library again.
fn variable(name: &str) -> Option<String> {
    println!("cargo:rerun-if-env-changed={name}");
    env::var(name).ok().filter(|v| !v.trim().is_empty())
}

/// The C compiler and its first arguments: `CC_<target>`, then for another target the linker of `.cargo/config.toml`, which
/// is the GCC of this target and which cargo gives in `RUSTC_LINKER`, then `CC`, then `cc`.
fn pick_cc(target: &str, host: &str) -> Vec<String> {
    let linker = || (target != host).then(|| variable("RUSTC_LINKER")).flatten();
    variable(&format!("CC_{}", target.replace('-', "_")))
        .or_else(linker)
        .or_else(|| variable("CC"))
        .unwrap_or_else(|| "cc".to_string())
        .split_whitespace()
        .map(String::from)
        .collect()
}

/// The archiver: `AR_<target>`, then that of the GCC of another target, then `AR`, then `ar`.
fn pick_ar(target: &str, host: &str, cc: &str) -> String {
    let of_cc = || {
        let candidate = format!("{}ar", cc.strip_suffix("gcc")?);
        (target != host && Command::new(&candidate).arg("--version").output().is_ok())
            .then_some(candidate)
    };
    variable(&format!("AR_{}", target.replace('-', "_")))
        .or_else(of_cc)
        .or_else(|| variable("AR"))
        .unwrap_or_else(|| "ar".to_string())
}
