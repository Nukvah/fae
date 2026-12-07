//! One app version: the three workspaces (core/, core/gpu/, core/backend/) carry the same
//! `[workspace.package] version`. Fae.exe shows it (splash, self-test), so a build stops here when
//! the CPU core or the GPU core was left behind after a bump.
fn workspace_version(path: &str) -> Option<String> {
    let txt = std::fs::read_to_string(path).ok()?;
    txt.lines().skip_while(|l| l.trim() != "[workspace.package]").skip(1).take_while(|l| !l.trim().starts_with('['))
        .find_map(|l| {
            let r = l.trim().strip_prefix("version")?.split('#').next()?;
            Some(r.trim_start_matches([' ', '=']).trim().trim_matches('"').to_string())
        })
}

fn main() {
    let app = std::env::var("CARGO_PKG_VERSION").unwrap();
    for p in ["../../Cargo.toml", "../../gpu/Cargo.toml"] {
        println!("cargo:rerun-if-changed={p}");
        match workspace_version(p) {
            Some(v) if v == app => {}
            Some(v) => panic!("{p} has version {v}, the app (core/backend/Cargo.toml) has {app}: set the same version in all three"),
            None => println!("cargo:warning=no [workspace.package] version in {p}"),
        }
    }
}
