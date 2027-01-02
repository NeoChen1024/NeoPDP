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

    println!("cargo:rerun-if-changed={}", shim_c.display());
    println!(
        "cargo:rerun-if-changed={}",
        sljit_src.join("sljitLir.c").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        sljit_src.join("sljitLir.h").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        sljit_src.join("sljitConfig.h").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        sljit_src.join("sljitConfigCPU.h").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        sljit_src.join("sljitConfigInternal.h").display()
    );

    let target = env::var("TARGET").unwrap();
    let host = env::var("HOST").unwrap();
    let cc = pick_cc(&target, &host);
    let ar = pick_ar(&target, &host, &cc);

    let obj = out_dir.join("sljit_shim.o");
    let lib = out_dir.join("libsljit_shim.a");

    let mut cmd = Command::new(&cc);
    cmd.arg("-O2")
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
        .unwrap_or_else(|e| panic!("failed to invoke C compiler '{cc}': {e}"));
    assert!(status.success(), "C compiler '{cc}' failed compiling sljit");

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

fn pick_cc(target: &str, host: &str) -> String {
    let target_us = target.replace('-', "_");
    if let Ok(v) = env::var(format!("CC_{target_us}")) {
        return v;
    }
    let target_upper = target_us.to_ascii_uppercase();
    if let Ok(v) = env::var(format!("CARGO_TARGET_{target_upper}_LINKER")) {
        return v;
    }
    if target == host {
        return env::var("CC").unwrap_or_else(|_| "cc".to_string());
    }
    if target == "armv7-unknown-linux-musleabihf" {
        return "armv7l-linux-gnueabihf-gcc".to_string();
    }
    env::var("CC").unwrap_or_else(|_| "cc".to_string())
}

fn pick_ar(target: &str, host: &str, cc: &str) -> String {
    let target_us = target.replace('-', "_");
    if let Ok(v) = env::var(format!("AR_{target_us}")) {
        return v;
    }
    if target != host
        && let Some(prefix) = cc.strip_suffix("gcc")
    {
        let candidate = format!("{prefix}ar");
        if Command::new(&candidate).arg("--version").output().is_ok() {
            return candidate;
        }
    }
    env::var("AR").unwrap_or_else(|_| "ar".to_string())
}
