# Cleanup waves (CW)

Started 2026-12-07, after the last Python left the build (HEIC in Rust). Fae is a Rust app with a Tauri
window and an HTML / JS / CSS page (the page stays web: decided). What is left are leftovers of the Python
app and of the moves to Rust and the GPU. Each wave is one pull request; the app works after every one.
Back to the [roadmap](roadmap.md).

| Wave | What | Status |
|------|------|--------|
| CW1 | Dead code: the local HTTP server, the shell's fallback decoder, the external-encoder plumbing (`encoders\` folder, process runner), the B0–B7 wave tags of the command table, `encoder_info` and the "Pillow" JPEG labels | done (PR 21) |
| CW2 | Comments that point at the Python app (`core.py`, `engine.py`, `output.py`, "as Pillow …", wave numbers): keep the reason, drop the reference | done (PR 22) |
| CW3 | Docs: the finished plans (`rust-backend-plan.md`, `gpu-core-plan.md`) to `docs/history/`, `roadmap.md` trimmed to what is open, Python / PyInstaller lines out of `.gitignore` | done (PR 23) |
| CW4 | One app version for every crate (back end 0.7.0, GPU core 0.7.2, CPU core 0.17.0 before); the GPU spike page (`gpu-spike.html`, `--gpu-spike`) removed | in progress |
| CW5 | Once every filter is a GPU kit filter: the CPU core (`fastedit-core`, its WebAssembly preview) shrunk or removed, and with it the Rust 1.100.0 pin (`core/rust-toolchain.toml`) | later |

## CW1: dead code
- `app.rs`: `start_server` and its HTTP handling (only the pywebview shell and the Python tests used it).
  `serve` stays: Fae.exe's `fae` protocol answers with it.
- `lib.rs`: the fallback decoder (`with_fallback`, `Fallback`) and `give_source`: the Python shell opened what
  Rust couldn't. `Config::encoders_dir`, `encoders()`, `preview_begin`, `put_preview`. The `Wave` tags:
  `COMMANDS` is now (name, what it does), the shell's own commands are in `SHELL_COMMANDS`.
- `run.rs`: running external encoder processes (cjpegli) and `TempDir`; only the cancellation is left.
- `encode.rs`: `Encoders`, `normalised`; `avif.rs`: `aom_version`.
- `encoder_info`: jpegli and libaom are always built in, so the UI's checks and its "JPEG · Pillow",
  "JPEG (Pillow)", "cjpegli.exe missing" and "preview needs Pillow" texts could not show any more.
- The `encoders\` folder (repository, `.gitignore`, `build.bat`, `paths.rs`).

## CW2: comments
- Doc comments that named the Python function a piece was ported from (`api.py`, `engine.py`, `core.py`,
  `output.py`, `geometry.py`, `colour.py`, `edit.py`, `config.py`, `avif.py`, `jpeg.py`, …) now say what the
  code does. The wave tags (B0–B7, G0–G7) are gone from comments.
- Kept on purpose: where an algorithm is Pillow's, OpenCV's or NumPy's (resampling, `warpAffine`, the
  percentiles, `np.clip` semantics), the name stays: it says which maths the code follows exactly.
- UI comments that said "Python" for the back end now say the back end.

## CW3: docs
- `rust-backend-plan.md` and `gpu-core-plan.md` moved to `docs/history/`, each with a note that it is finished;
  links to them updated (some pointed at a `claude/` folder that no longer exists).
- `roadmap.md`: only what is open (the Python leftovers, the Python tests and the docs items are done or moved
  here); the licence list follows the libraries in use.
- `development.md`: the back end and GPU core sections describe what is, not the move.
- `redesign-right-panel.md`: 1.2 (solved by the GPU core), the parked "Mid/Detail on more than one Adjustments"
  (done) and the encoder paths setting (no external encoders) removed.
- `filter-kit.md`: wave tags and a link to a file that no longer exists.
- `.gitignore`: the Python and PyInstaller entries (`dist/` stays: build.bat's output).

## CW4: one version, no spike page
- `core/`, `core/gpu/` and `core/backend/` all carry the app version (0.7.0, what the splash shows). To bump,
  change it in all three `Cargo.toml`s: `fae-backend`'s `build.rs` stops the build when one was left behind.
  The GPU core's version in `gpu_info` is now the app's `CARGO_PKG_VERSION` (no more `FAE_GPU_VERSION`).
- `ui/gpu-spike.html`, `ui/js/gpu-spike.js` and `--gpu-spike` removed: the WebGPU feasibility page from before
  the GPU core; `--selftest` still shows the GPU core, its adapter and its check.
