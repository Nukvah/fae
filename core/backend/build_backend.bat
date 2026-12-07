@echo off
rem Builds the Rust back end (docs/rust-backend-plan.md): Python extension fae_backend -> installed into
rem the current Python (pip), for the tests (tests\fastedit\backend.py; Fae.exe links the library itself). Checks:
rem   python tests\stage\stage_check.py --impl rust   the stage (decode, ...) in Rust vs the goldens
rem   python tests\backend\commands_check.py   the commands moved so far, against their Python behaviour
rem   python tests\backend\encoders_check.py   the encoders (B4), against the Python ones
rem   python tests\backend\process_check.py   Process and the encoded compare (B5), against the Python path
rem   python tests\backend\app_check.py   file lists and the local HTTP server (B6), against the Python versions
rem It links the CPU core (core\fastedit-core) and the GPU core (core\gpu\fae-gpu) as crates: Process and the
rem encoded compare run in it; their own build scripts are still needed for the live preview's WebAssembly.
setlocal
cd /d "%~dp0"

where cargo >nul 2>nul || (
  echo Rust is not installed. Get it from https://rustup.rs and run this again.
  exit /b 1
)

rem CMake builds libaom (AVIF's encoder, core\backend\fae-aom): on PATH, or Visual Studio's own copy, or cmake.org's
where cmake >nul 2>nul || for /f "usebackq delims=" %%c in (`"%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe" -latest -products * -find Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe 2^>nul`) do set "PATH=%%~dpc;%PATH%"
where cmake >nul 2>nul || if exist "%ProgramFiles%\CMake\bin\cmake.exe" set "PATH=%ProgramFiles%\CMake\bin;%PATH%"
where cmake >nul 2>nul || (
  echo CMake is not installed ^(it builds libaom, the AVIF encoder^). Add the C++ CMake tools for Windows
  echo component in the Visual Studio Installer, or: winget install Kitware.CMake
  exit /b 1
)

echo === Python extension (fae_backend) ===
python -m pip install -q -U "maturin>=1.7,<2" || goto :fail
if exist target\wheels rmdir /s /q target\wheels
rem libjpeg-turbo's SIMD code and libaom's assembly need nasm to build: same pixels, about 40 %% faster on big
rem JPEGs, AVIF encodes several times faster
set FEAT=
rem nasm's installer does not always put it on PATH (winget installs it per user): look in its usual folders too
where nasm >nul 2>nul || for %%d in ("%ProgramFiles%\NASM" "%LOCALAPPDATA%\bin\NASM" "%LOCALAPPDATA%\Programs\NASM") do if exist "%%~d\nasm.exe" set "PATH=%%~d;%PATH%"
where nasm >nul 2>nul && set FEAT=--features simd
if "%FEAT%"=="" echo nasm not found: JPEG decoding and libaom (AVIF) without SIMD (same pixels / same kind of files, slower). Get it with: winget install nasm
pushd fae-backend-py
rem x86-64-v2 (SSE4.2), as the CPU core's build_core.bat: floor() is one instruction, same results (no FMA)
set "RUSTFLAGS=-C target-cpu=x86-64-v2"
python -m maturin build --release %FEAT% --out ..\target\wheels || (set RUSTFLAGS= & popd & goto :fail)
set RUSTFLAGS=
popd
for %%f in (target\wheels\fae_backend-*.whl) do python -m pip install -q --force-reinstall --no-deps "%%f" || goto :fail
python -c "import fae_backend as b; print('fae_backend', b.version(), '-', len(b.commands()), 'of', len(b.table()), 'commands in Rust')" || goto :fail
python -c "import sys; sys.path.insert(0, r'..\..\tests'); from fastedit import backend; i = backend.shared().call('core_info'); g = i['gpu']; print('CPU core', i['version'], '-', i['threads'], 'threads; GPU core:', (g['version'] + ' on ' + g['name'] + ' (' + g['backend'] + ')') if g['ok'] else g['error'])" || goto :fail
python -c "import sys; sys.path.insert(0, r'..\..\tests'); from fastedit import backend; import fae_backend as f; print('features:', f.features() or 'none'); b = backend.shared(); print('HEIC: libheif', b._b.heif_info()[1], 'from', b._b.heif_info()[0])" || echo HEIC: libheif not found - HEIC files can't be opened. It comes with pillow-heif: pip install pillow-heif

echo.
echo Rust back end built: Python extension fae_backend installed
exit /b 0

:fail
echo.
echo Building the Rust back end failed.
exit /b 1
