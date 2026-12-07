# Fae: building, tests and internals

How to build Fae.exe, run the tests, and how the cores fit together. Back to the [README](../README.md).

## Requirements

- Windows 10/11 with the WebView2 runtime (part of Windows; the bundled encoders are Windows builds)
- To build: Rust from https://rustup.rs (MSVC build tools) and Python 3.10+ (only for pillow-heif's libheif,
  for HEIC): `pip install -r requirements.txt`

HEIC / HEIF open through the libheif that comes with `pillow-heif` (`build.bat` copies it into `heif\` next to
`Fae.exe`); JPEG XL, AVIF and the rest are built in.

### Encoders

No encoder binary is needed: both are built into the app.

JPEG is encoded and decoded by jpegli: the `fae-jpegli` crate (`core/backend/fae-jpegli`) compiles jpegli
(google/jpegli) and the part of Highway it needs from source with the C++ compiler, linked statically. CMake
only downloads the pinned commits (jpegli, Highway, and three libjpeg-turbo headers) and the build checks their
content's SHA-256. No Perl or nasm needed for it. Offline: `FAE_JPEGLI_SRC` (a `git clone --recursive` of
google/jpegli) or `FAE_JPEGLI_DOWNLOADS` (a folder with the three tarballs).

AVIF is encoded by libaom, built into the app: the `fae-aom` crate (`core/backend/fae-aom`) builds the pinned
libaom release from source with **CMake** and **Perl**, and links it statically. `build.bat` and
`test_backend.bat` find them through `core/backend/fae-aom/find_tools.bat`: on PATH, Visual Studio's own CMake
(the "C++ CMake tools for Windows" component), cmake.org's installer, Strawberry Perl, Git for Windows' perl, or
MSYS2 (`pacman -S mingw-w64-ucrt-x86_64-cmake perl`; another MSYS2 folder than `C:\msys64` goes in `MSYS2_ROOT`).
The CMake has to be a Windows build with the Visual Studio generators: MSYS2's `ucrt64` / `mingw64` one is, its
`usr\bin` one isn't. The build downloads the source tarball once (SHA-256 checked); `FAE_AOM_TARBALL` (a local copy
of it) or `FAE_AOM_SRC` (an unpacked source tree) build without the download. With nasm installed, libaom gets
its assembly too; without it libaom is plain C (same kind of files, AVIF several times slower).

The app shows which encoder is in use.

## Building and running

```
build.bat                             # -> dist\Fae\Fae.exe (with ui\, encoders\, heif\ next to it); zip dist\Fae
dist\Fae\Fae.exe [images or folders...]
dist\Fae\Fae.exe --debug              # opens the web inspector
dist\Fae\Fae.exe --selftest           # checks the window (cross-origin isolation, WASM, threads) and the cores
dist\Fae\Fae.exe --native-frame       # normal Windows title bar instead of the app's own header
dist\Fae\Fae.exe --no-gpu             # live preview and Process without the GPU core
core\backend\target\release\Fae.exe   # a build also runs from the repository: its ui\ and settings
```

The splash window shows `ui/splash.jpg`, a new picture each release (any size; it is cropped to a square,
its centre-right kept). An optional `ui/splash.json`, `{"credit": "Artwork: Mirelle"}`, adds a credit line.

Settings are saved to `fae_settings.json` next to `Fae.exe`, your presets to `fae_presets.json`. Not yet: the
few AVIF files the Rust decoder can't open (grid images, premultiplied alpha).

## Rust core

All edit math runs in one Rust crate (`core/`), built twice: linked into the Rust back end (Process, lossy
compare preview) and as WebAssembly (`ui/wasm/`, the live preview, multithreaded in
its own worker: `ui/js/preview-worker.js`). The UI only computes the tables the sliders stand for
(`ui/js/edit-math.js`); there is no NumPy or JS fallback, so the core has to be built:

```
core\build_core.bat        # needs Rust from https://rustup.rs (MSVC build tools)
```

`build.bat` runs it too. The Rust version is pinned in `core/rust-toolchain.toml` (the threaded
WebAssembly build rebuilds Rust's standard library; the script adds the `rust-src` component itself).
Without `ui/wasm/` the preview shows the unedited image and says so. `FASTEDIT_COI=0` turns off the cross-origin isolation headers the
threaded WebAssembly needs.

### Tests

There are no pixel-exact golden tests: filters aim to approximate the look, not match old outputs bit for bit.
What is checked:

```
cd core && cargo test               # the CPU core's own unit tests
cd core\gpu && cargo test -p fae-gpu
core\backend\test_backend.bat      # the back end's unit tests (cargo test)
Fae.exe --selftest                  # WebView2 checks + live-preview timings
```

### Rust back end

The Python back end moved to Rust wave by wave (`core/backend/`, plan in `docs/rust-backend-plan.md`): one
table of commands, run by the app (`core/backend/fae-app`, the Tauri shell: window, dialogs, drag-drop,
Ctrl+V). `ui/js/bridge.js` is
the only UI file that knows the shell. In Rust: settings, presets, opening images (with the same pixels
Pillow gave, AVIF through rav1d; HEIC through the libheif that comes with pillow-heif; with
[nasm](https://nasm.us) installed, the builds use libjpeg-turbo's faster SIMD code), crop / rotate / flip,
resizing, the file-list thumbnails, White-Patch / Gray-Edge and the whole stage with its cache and previews
(Pillow's, OpenCV's and NumPy's maths ported, multi-threaded), the encoders (PNG, WebP, JPEG, AVIF through
libaom, saving), Process and the encoded compare (the back end links the CPU core and the GPU
core as crates), file lists and serving the page. The Python versions it replaced are gone:

```
core\backend\test_backend.bat            # cargo test of the back end
cd core\backend && cargo test -p fae-app
```

Plan, status and how the waves were done: `docs/rust-backend-plan.md`.

### GPU core (in progress)

The edit math is moving to the GPU (wgpu + WGSL shaders, `core/gpu/`), in waves. The GPU core runs
every tool (Point correction, Adjustments with Mid/Detail, Curves, Perceptual Saturation, Film Effect,
Super Contrast, Sharpen) and counts the histograms. The live preview uses it whenever WebGPU is
available (`ui/js/gpu-view.js`; the status bar says which core draws): it renders the image at full
resolution and draws it at exactly the screen's pixels on every change, pan and zoom, and the
histograms follow a dragged slider. Without a GPU the CPU core renders a copy of at most 2560 px on
the long side (zooming in shows it scaled up); crop mode and the preset thumbnails always use the
CPU core (small images). The GPU core compiles all its shaders once at start-up, behind the loading screen
(`ui/js/startup.js`; `Fae.exe --debug` logs how long each start-up step took). Process (and the encoded compare preview) renders on the GPU core too
(built into the Rust back end) when there is a device; otherwise, with `--no-gpu`, for an image too big for the GPU, or after a GPU error,
the CPU core renders it, with the same result within the tolerance rule. The GPU computes in f32 (the CPU core in f64): 99.99 % of the
values match exactly, the rest are 1 level off with rare outliers.

New filters are made with the filter kit (`docs/filter-kit.md`): a descriptor and a shader in
`core/gpu/fae-gpu/filters/`; the island, the Filters tile, the chain, presets, the preview and Process
follow from them. Kit filters run on the GPU only: without one they are skipped, and the status bar
and Process say so.

```
core\gpu\build_gpu.bat             # WebAssembly in ui/gpu/
Fae.exe --gpu-spike                 # WebGPU in the app window: limits, speed of the WebAssembly build
Fae.exe --no-gpu                    # live preview and Process on the CPU core only
Fae.exe --test-filters              # the kit's hidden test filters in the Filters list
```

## Project layout

```
ui/                    # the app's page
├── index.html
├── style.css
└── js/                # bridge (the shell), state, film-tables, film/*, edit-math, wasm-preview, render, compare, stage,
    │                  # view, gpu-view, curves, controls, files, tools, presets, instances, chain-presets, process,
    │                  # winchrome, init, crop
    └── film/          # one file per Film Effect preset (33×33×33 colour table)
core/                  # Rust core: fastedit-core (math), fastedit-wasm (live preview)
core/gpu/              # GPU core: fae-gpu (wgpu + WGSL) and its WebAssembly build
core/backend/          # Rust back end: fae-backend (every command), fae-aom (libaom, AVIF's encoder, built from
                       #   source), fae-jpegli (jpegli, JPEG's)
core/backend/fae-app/  # Fae.exe: the Tauri shell (window, the fae protocol for the page, dialogs, drag-drop, Ctrl+V)
build.bat              # dist\Fae\Fae.exe
requirements.txt       # building (pillow-heif's libheif; the app needs no Python)
```
