//! Builds jpegli (Google's JPEG encoder and decoder, github.com/google/jpegli) from source, with the part of
//! Highway (its SIMD library) it needs and the small C++ shim around both (src/shim.cc), all linked
//! statically. No CMake project: the sources are compiled by the `cc` crate; CMake only downloads and unpacks.
//!
//! The sources, each pinned to a commit (the ones jpegli's own submodules name):
//! - jpegli: lib/jpegli and lib/base;
//! - Highway: hwy/;
//! - libjpeg-turbo: only three headers (jpeglib.h, jmorecfg.h, jconfig.h.in): jpegli implements libjpeg's
//!   API on libjpeg's structs; none of libjpeg-turbo's code is built.
//! GitHub makes the tarballs on request (their bytes are not guaranteed), so what is checked is their
//! content: a SHA-256 over the files used (each file's SHA-256 and path, sorted), as `digest` below.
//!
//! Where from: `FAE_JPEGLI_SRC` (a jpegli tree whose third_party/highway and third_party/libjpeg-turbo are
//! filled, e.g. a `git clone --recursive`; not checked), else the three tarballs: from `FAE_JPEGLI_DOWNLOADS`
//! (a folder holding them, named as below) or downloaded once by CMake into the build folder.
//! Needs CMake (`CMAKE` names it, else `cmake` on PATH; on Windows find_tools.bat of fae-aom sets it) and a
//! C++17 compiler.
//!
//! SIMD: Highway picks the best of SSE2 / SSE4 at run time; AVX2 and AVX-512 are left out on purpose: they
//! use FMA, whose rounding differs, so the same file would decode to slightly different pixels on different
//! CPUs. Without them every x86-64 machine gives the same pixels and the same JPEG bytes.

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Dep {
    name: &'static str,
    repo: &'static str,
    commit: &'static str,
    /// what is used: folders (all files under them) or files, relative to the tree's root
    used: &'static [&'static str],
    digest: &'static str,
}

const JPEGLI: Dep = Dep {
    name: "jpegli",
    repo: "google/jpegli",
    commit: "c7d342c25d3587ac0110c915989ad94f414b6c8d",
    used: &["lib/jpegli/", "lib/base/", "LICENSE"],
    digest: "d3849d99159cc9b561c935cf69b61697834df8662cfc1ec18ca348c0cfdc0747",
};
const HIGHWAY: Dep = Dep {
    name: "highway",
    repo: "google/highway",
    commit: "271a9a0ed9de1232d9117f1572c3fe28f8542ec1",
    used: &["hwy/", "LICENSE"],
    digest: "fc40727b17efb5dff66c3fb7b68dd775bb2a77f094a34b4e129cf49c12a3329d",
};
const LIBJPEG_TURBO: Dep = Dep {
    name: "libjpeg-turbo",
    repo: "libjpeg-turbo/libjpeg-turbo",
    commit: "8ecba3647edb6dd940463fedf38ca33a8e2a73d1",
    used: &["jpeglib.h", "jmorecfg.h", "jconfig.h.in", "LICENSE.md"],
    digest: "bd52f4ba7392782221e7e44f9c7de516614dcfe7b442faecde0a885ca116967f",
};

/// Highway's x86 targets left out: everything with FMA (AVX2 and up), and SSSE3 (jpegli's default).
const HWY_DISABLED: &str = "(HWY_AVX10_2|HWY_AVX3_SPR|HWY_AVX3_ZEN4|HWY_AVX3_DL|HWY_AVX3|HWY_AVX2|HWY_SSSE3)";

/// Highway's library sources (the rest of hwy/ is headers, contrib and tests).
const HWY_SOURCES: &[&str] = &["abort.cc", "aligned_allocator.cc", "per_target.cc", "print.cc", "targets.cc", "timer.cc"];

fn cmake_script(out: &Path, name: &str, args: &[(&str, String)], script: &str) {
    let file = out.join(format!("fae-jpegli-{name}.cmake"));
    std::fs::write(&file, script).expect("write a CMake script");
    let mut cmd = Command::new(env::var("CMAKE").unwrap_or_else(|_| "cmake".into()));
    for (k, v) in args {
        cmd.arg(format!("-D{k}={v}"));
    }
    let st = cmd.arg("-P").arg(&file).status().expect("CMake not found: install it (Visual Studio's \"C++ CMake tools\", or cmake.org)");
    assert!(st.success(), "getting jpegli's source failed ({name})");
}

fn slash(p: &Path) -> String {
    p.display().to_string().replace('\\', "/")
}

/// Computes the content digest of `dep`'s used files under `root` and stops the build if it isn't the
/// pinned one. The same script prints a new digest when a commit is changed (it says what it found).
fn verify(out: &Path, dep: &Dep, root: &Path) {
    let used = dep.used.join(";");
    let script = format!(
        r#"set(files "")
foreach(u IN LISTS USED)
  if(u MATCHES "/$")
    file(GLOB_RECURSE fs LIST_DIRECTORIES false RELATIVE "${{ROOT}}" "${{ROOT}}/${{u}}*")
    list(APPEND files ${{fs}})
  else()
    list(APPEND files "${{u}}")
  endif()
endforeach()
list(SORT files)
set(acc "")
foreach(f IN LISTS files)
  file(SHA256 "${{ROOT}}/${{f}}" h)
  string(APPEND acc "${{h}}  ${{f}}\n")
endforeach()
string(SHA256 digest "${{acc}}")
if(NOT digest STREQUAL "{want}")
  message(FATAL_ERROR "${{ROOT}}: not {name} {commit} (content SHA-256 ${{digest}})")
endif()
"#,
        want = dep.digest,
        name = dep.name,
        commit = dep.commit
    );
    cmake_script(out, &format!("verify-{}", dep.name), &[("ROOT", slash(root)), ("USED", used)], &script);
}

/// The unpacked, checked tree of `dep` in the build folder.
fn fetch(out: &Path, dep: &Dep) -> PathBuf {
    let dir = out.join(format!("{}-{}", dep.name, dep.commit));
    let ok = out.join(format!("{}-{}.ok", dep.name, dep.commit));
    if ok.exists() {
        return dir;
    }
    let file = format!("{}-{}.tar.gz", dep.name, dep.commit);
    let tarball = match env::var("FAE_JPEGLI_DOWNLOADS") {
        Ok(d) => PathBuf::from(d).join(&file),
        Err(_) => {
            let t = out.join(&file);
            if !t.exists() {
                let url = format!("https://github.com/{}/archive/{}.tar.gz", dep.repo, dep.commit);
                let part = out.join(format!("{file}.part"));
                let script = format!(
                    "file(DOWNLOAD \"{url}\" \"${{DST}}\" STATUS st TLS_VERIFY ON)\n\
                     list(GET st 0 code)\n\
                     if(NOT code EQUAL 0)\n  message(FATAL_ERROR \"downloading {url} failed: ${{st}}\")\nendif()\n"
                );
                cmake_script(out, &format!("download-{}", dep.name), &[("DST", slash(&part))], &script);
                std::fs::rename(&part, &t).expect("keep the download");
            }
            t
        }
    };
    if dir.exists() {
        std::fs::remove_dir_all(&dir).expect("clear an old unpacked tree");
    }
    // GitHub's tarballs hold one folder, <repo name>-<commit>: only the used files are unpacked
    let top = format!("{}-{}", dep.repo.rsplit('/').next().unwrap(), dep.commit);
    let patterns: Vec<String> = dep.used.iter().map(|u| format!("{top}/{u}")).collect();
    let script = "file(ARCHIVE_EXTRACT INPUT \"${SRC}\" DESTINATION \"${OUT}\" PATTERNS ${PATTERNS})\n\
                  file(RENAME \"${OUT}/${TOP}\" \"${DIR}\")\n";
    cmake_script(
        out,
        &format!("extract-{}", dep.name),
        &[("SRC", slash(&tarball)), ("OUT", slash(out)), ("TOP", top), ("DIR", slash(&dir)), ("PATTERNS", patterns.join(";"))],
        script,
    );
    verify(out, dep, &dir);
    std::fs::write(&ok, "").expect("mark the tree checked");
    dir
}

/// jconfig.h from libjpeg-turbo's template, as jpegli's own build makes it (libjpeg 6.2 API, 8-bit samples,
/// in-memory source / destination).
fn jconfig(template: &str) -> String {
    let mut s = String::new();
    for line in template.lines() {
        let line = line
            .replace("@JPEG_LIB_VERSION@", "62")
            .replace("@VERSION@", "\"jpegli\"")
            .replace("@LIBJPEG_TURBO_VERSION_NUMBER@", "0")
            .replace("@BITS_IN_JSAMPLE@", "8");
        if let Some(rest) = line.strip_prefix("#cmakedefine ") {
            let name = rest.split_whitespace().next().unwrap_or("");
            if name == "MEM_SRCDST_SUPPORTED" {
                s.push_str(&format!("#define {name} 1\n"));
            } else {
                s.push_str(&format!("/* #undef {name} */\n"));
            }
        } else {
            s.push_str(&line);
            s.push('\n');
        }
    }
    s
}

fn main() {
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    println!("cargo:rerun-if-env-changed=FAE_JPEGLI_SRC");
    println!("cargo:rerun-if-env-changed=FAE_JPEGLI_DOWNLOADS");
    println!("cargo:rerun-if-env-changed=CMAKE");
    let (jpegli, hwy, ljt) = match env::var("FAE_JPEGLI_SRC") {
        Ok(src) => {
            let src = PathBuf::from(src);
            (src.clone(), src.join("third_party/highway"), src.join("third_party/libjpeg-turbo"))
        }
        Err(_) => (fetch(&out, &JPEGLI), fetch(&out, &HIGHWAY), fetch(&out, &LIBJPEG_TURBO)),
    };

    // libjpeg's public headers, where jpegli's sources look for them (<jpeglib.h>)
    let inc = out.join("include");
    std::fs::create_dir_all(&inc).unwrap();
    for h in ["jpeglib.h", "jmorecfg.h"] {
        std::fs::copy(ljt.join(h), inc.join(h)).unwrap_or_else(|e| panic!("{}: {e}", ljt.join(h).display()));
    }
    let tpl = std::fs::read_to_string(ljt.join("jconfig.h.in")).expect("libjpeg-turbo's jconfig.h.in");
    std::fs::write(inc.join("jconfig.h"), jconfig(&tpl)).unwrap();

    let static_crt = env::var("CARGO_CFG_TARGET_FEATURE").unwrap_or_default().split(',').any(|f| f == "crt-static");
    let msvc = env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    let mut b = cc::Build::new();
    b.cpp(true)
        .std("c++17")
        .include(&jpegli)
        .include(&hwy)
        .include(&inc)
        .define("HWY_DISABLED_TARGETS", HWY_DISABLED)
        .define("_CRT_SECURE_NO_WARNINGS", None)
        .static_crt(static_crt)
        // also in debug builds of the app: a debug jpegli is far too slow for the tests
        .opt_level(2)
        .debug(false)
        .warnings(false);
    if msvc {
        b.flag("/EHsc").flag("/bigobj");
    } else {
        b.flag("-fno-math-errno").flag("-fmerge-all-constants");
    }
    let mut n = 0;
    for e in std::fs::read_dir(jpegli.join("lib/jpegli")).expect("jpegli's lib/jpegli") {
        let p = e.unwrap().path();
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        // the library's sources: not the tests, the test helpers, the fuzzer or the libjpeg-named wrapper
        if name.ends_with(".cc") && !name.ends_with("_test.cc") && !name.starts_with("test_") && !name.starts_with("libjpeg_") && name != "fuzztest.cc" {
            b.file(&p);
            n += 1;
        }
    }
    assert!(n > 20, "jpegli's sources not found in {}", jpegli.display());
    for f in HWY_SOURCES {
        b.file(hwy.join("hwy").join(f));
    }
    b.file("src/shim.cc");
    b.compile("fae_jpegli");
    if env::var("CARGO_CFG_TARGET_FAMILY").as_deref() == Ok("unix") {
        println!("cargo:rustc-link-lib=m");
        println!("cargo:rustc-link-lib=pthread");
    }
    println!("cargo:rerun-if-changed=src/shim.cc");
    println!("cargo:rerun-if-changed=build.rs");
}
