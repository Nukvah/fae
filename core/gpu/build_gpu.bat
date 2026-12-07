@echo off
rem Builds the GPU core (wgpu + WGSL, see claude/gpu-core-plan.md): WebAssembly for the preview -> ui\gpu\
rem Same Rust as the CPU core (core\rust-toolchain.toml). The live preview uses ui\gpu\ when every
rem tool of the edit runs on the GPU (ui\js\gpu-view.js). Checks:
rem   cargo test -p fae-gpu (in core\gpu)   the GPU core's own tests
rem   Fae.exe --gpu-spike                 WebGPU in the app window, speed of the WebAssembly build
setlocal
cd /d "%~dp0"

where cargo >nul 2>nul || (
  echo Rust is not installed. Get it from https://rustup.rs and run this again.
  exit /b 1
)

echo === WebAssembly (WebGPU) ===
rustup target add wasm32-unknown-unknown || goto :fail
rem wasm-bindgen CLI must be exactly the version in Cargo.lock (the same as the CPU core's today)
set WBV=
for /f "tokens=2 delims=@" %%v in ('cargo pkgid -p wasm-bindgen') do set WBV=%%v
if "%WBV%"=="" goto :fail
set HAVE=
for /f "tokens=2" %%v in ('wasm-bindgen --version 2^>nul') do set HAVE=%%v
if not "%HAVE%"=="%WBV%" (
  echo Installing wasm-bindgen-cli %WBV% ^(one time, takes a few minutes^)
  cargo install wasm-bindgen-cli --version %WBV% --locked || goto :fail
)
rem plain single-threaded build: no atomics / build-std needed (the GPU does the work)
set RUSTFLAGS=
cargo build -p fae-gpu-wasm --release --target wasm32-unknown-unknown || goto :fail
if exist ..\..\ui\gpu rmdir /s /q ..\..\ui\gpu
wasm-bindgen --target web --out-dir ..\..\ui\gpu target\wasm32-unknown-unknown\release\fae_gpu_wasm.wasm || goto :fail

echo.
echo GPU core built: WebAssembly in ui\gpu\
exit /b 0

:fail
echo.
echo Building the GPU core failed.
exit /b 1
