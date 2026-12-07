@echo off
rem Tests the Rust back end (docs/rust-backend-plan.md): cargo test of fae-aom, fae-jpegli and fae-backend.
rem Fae.exe (build.bat) links the library itself; this script only runs its tests.
rem It links the CPU core (core\fastedit-core) and the GPU core (core\gpu\fae-gpu) as crates.
setlocal
cd /d "%~dp0"

where cargo >nul 2>nul || (
  echo Rust is not installed. Get it from https://rustup.rs and run this again.
  exit /b 1
)

rem CMake and Perl build libaom (AVIF's encoder; CMake also fetches jpegli, JPEG's): found on PATH, in Visual Studio, Git, MSYS2 ... (see the script)
call fae-aom\find_tools.bat || exit /b 1

rem libaom's assembly needs nasm to build: AVIF encodes several times faster (jpegli's SIMD needs nothing)
set FEAT=
rem nasm's installer does not always put it on PATH (winget installs it per user): look in its usual folders too
where nasm >nul 2>nul || for %%d in ("%ProgramFiles%\NASM" "%LOCALAPPDATA%\bin\NASM" "%LOCALAPPDATA%\Programs\NASM") do if exist "%%~d\nasm.exe" set "PATH=%%~d;%PATH%"
where nasm >nul 2>nul && set FEAT=--features fae-backend/simd
if "%FEAT%"=="" echo nasm not found: libaom (AVIF) without its assembly (the same kind of files, slower). Get it with: winget install nasm

echo === cargo test (back end) ===
rem x86-64-v2 (SSE4.2), as the other builds
set "RUSTFLAGS=-C target-cpu=x86-64-v2"
cargo test --release %FEAT% || (set RUSTFLAGS= & goto :fail)
set RUSTFLAGS=

echo.
echo Rust back end: tests passed
exit /b 0

:fail
echo.
echo Testing the Rust back end failed.
exit /b 1
