//! Builds libaom (the AV1 encoder only) from its release source with CMake, and the small C shim around its
//! encoder API (src/shim.c), both linked statically.
//!
//! The source: `FAE_AOM_SRC` (an unpacked libaom tree), else the pinned release tarball, downloaded once by
//! CMake itself (SHA-256 checked) into the build folder; `FAE_AOM_TARBALL` points at a local copy instead.
//! Needs CMake (`CMAKE` names it, else `cmake` on PATH), Perl (`PERL`, else found by CMake) and a C compiler;
//! with the `asm` feature also nasm (on PATH). On Windows find_tools.bat sets CMAKE and PERL.

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

const VERSION: &str = "3.15.3";
const SHA256: &str = "12c01dc731ed7b5a999e28120b45bf58a002ba3435a4ba2cfbc1e084a27c9c04";
const URL: &str = "https://storage.googleapis.com/aom-releases/libaom-3.15.3.tar.gz";

fn cmake_script(out: &Path, args: &[(&str, &Path)], script: &str) {
    let file = out.join("fae-aom-fetch.cmake");
    std::fs::write(&file, script).expect("write the fetch script");
    let mut cmd = Command::new(env::var("CMAKE").unwrap_or_else(|_| "cmake".into()));
    for (k, v) in args {
        cmd.arg(format!("-D{k}={}", v.display()));
    }
    let st = cmd.arg("-P").arg(&file).status().expect("CMake not found: install it (Visual Studio's \"C++ CMake tools\", or cmake.org)");
    assert!(st.success(), "getting libaom's source failed");
}

/// The libaom source tree to build.
fn source(out: &Path) -> PathBuf {
    println!("cargo:rerun-if-env-changed=FAE_AOM_SRC");
    println!("cargo:rerun-if-env-changed=FAE_AOM_TARBALL");
    if let Ok(src) = env::var("FAE_AOM_SRC") {
        return PathBuf::from(src);
    }
    let dir = out.join(format!("libaom-{VERSION}"));
    if dir.join("CMakeLists.txt").exists() {
        return dir;
    }
    let tarball = match env::var("FAE_AOM_TARBALL") {
        Ok(t) => PathBuf::from(t),
        Err(_) => {
            let t = out.join(format!("libaom-{VERSION}.tar.gz"));
            let script = format!(
                "file(DOWNLOAD \"{URL}\" \"${{DST}}\" EXPECTED_HASH SHA256={SHA256} STATUS st TLS_VERIFY ON)\n\
                 list(GET st 0 code)\n\
                 if(NOT code EQUAL 0)\n  message(FATAL_ERROR \"downloading {URL} failed: ${{st}}\")\nendif()\n"
            );
            cmake_script(out, &[("DST", &t)], &script);
            t
        }
    };
    let script = format!(
        "file(SHA256 \"${{SRC}}\" h)\n\
         if(NOT h STREQUAL \"{SHA256}\")\n  message(FATAL_ERROR \"${{SRC}}: not libaom {VERSION} (SHA-256 ${{h}})\")\nendif()\n\
         file(ARCHIVE_EXTRACT INPUT \"${{SRC}}\" DESTINATION \"${{OUT}}\")\n"
    );
    cmake_script(out, &[("SRC", &tarball), ("OUT", out)], &script);
    dir
}

fn main() {
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let src = source(&out);
    let asm = env::var_os("CARGO_FEATURE_ASM").is_some();
    let static_crt = env::var("CARGO_CFG_TARGET_FEATURE").unwrap_or_default().split(',').any(|f| f == "crt-static");

    let mut cfg = cmake::Config::new(&src);
    // libaom generates sources with Perl: PERL names the one to use (find_tools.bat sets it on Windows)
    println!("cargo:rerun-if-env-changed=PERL");
    if let Ok(perl) = env::var("PERL") {
        cfg.define("PERL_EXECUTABLE", perl);
    }
    cfg.profile("Release") // also in debug builds of the app: a debug libaom is far too slow for the tests
        .define("BUILD_SHARED_LIBS", "OFF")
        .define("CONFIG_AV1_DECODER", "0")
        .define("CONFIG_AV1_ENCODER", "1")
        .define("ENABLE_DOCS", "OFF")
        .define("ENABLE_EXAMPLES", "OFF")
        .define("ENABLE_TESTDATA", "OFF")
        .define("ENABLE_TESTS", "OFF")
        .define("ENABLE_TOOLS", "OFF")
        .define("ENABLE_CCACHE", "OFF")
        .define("CONFIG_TUNE_VMAF", "0")
        .define("CONFIG_TUNE_BUTTERAUGLI", "0")
        .static_crt(static_crt)
        .define("CMAKE_MSVC_RUNTIME_LIBRARY", if static_crt { "MultiThreaded" } else { "MultiThreadedDLL" })
        .build_target("aom");
    if asm {
        cfg.define("ENABLE_NASM", "ON");
    } else {
        println!("cargo:warning=libaom built without assembly (no `asm` feature / nasm): AVIF encodes are much slower");
        cfg.define("AOM_TARGET_CPU", "generic");
    }
    let dst = cfg.build();
    // build_target: the library stays in the build tree (Release\ under multi-config generators)
    let build = dst.join("build");
    for d in [build.join("Release"), build.clone()] {
        println!("cargo:rustc-link-search=native={}", d.display());
    }

    cc::Build::new()
        .file("src/shim.c")
        .include(&src)
        .static_crt(static_crt)
        .warnings(true)
        .compile("fae_aom_shim");
    println!("cargo:rustc-link-lib=static=aom");
    if env::var("CARGO_CFG_TARGET_FAMILY").as_deref() == Ok("unix") {
        println!("cargo:rustc-link-lib=m");
        println!("cargo:rustc-link-lib=pthread");
    }
    println!("cargo:rerun-if-changed=src/shim.c");
    println!("cargo:rerun-if-changed=build.rs");
}
