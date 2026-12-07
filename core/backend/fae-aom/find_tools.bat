@echo off
rem Finds what building libaom (AVIF's encoder, this crate) and fetching jpegli (fae-jpegli) need on Windows, for build.bat and
rem core\backend\build_backend.bat (call it; it sets the caller's variables):
rem   CMAKE  a CMake that has the Visual Studio generators (cargo's cmake crate and build.rs run it)
rem   PERL   perl.exe (libaom's build generates sources with it)
rem Neither folder goes on PATH (MSYS2's / Git's usr\bin would shadow Windows tools there).
rem Looked for: CMAKE / PERL already set, PATH, Visual Studio's own CMake, cmake.org's installer, Strawberry
rem Perl, Git for Windows' perl, and MSYS2 (MSYS2_ROOT, default C:\msys64: its ucrt64 / mingw64 / clang64
rem CMake, its usr\bin\perl). Exit code 1 when one is missing, with what to install.
if not defined MSYS2_ROOT set "MSYS2_ROOT=C:\msys64"
set "FAE_CMAKE="
set "FAE_PERL="

if defined CMAKE call :try_cmake "%CMAKE%"
for /f "delims=" %%c in ('where cmake 2^>nul') do call :try_cmake "%%c"
set "VSWHERE=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe"
if exist "%VSWHERE%" for /f "usebackq delims=" %%c in (`"%VSWHERE%" -latest -products * -find Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe`) do call :try_cmake "%%c"
call :try_cmake "%ProgramFiles%\CMake\bin\cmake.exe"
for %%e in (ucrt64 mingw64 clang64) do call :try_cmake "%MSYS2_ROOT%\%%e\bin\cmake.exe"

if defined PERL call :try_perl "%PERL%"
for /f "delims=" %%p in ('where perl 2^>nul') do call :try_perl "%%p"
call :try_perl "C:\Strawberry\perl\bin\perl.exe"
call :try_perl "%ProgramFiles%\Git\usr\bin\perl.exe"
call :try_perl "%MSYS2_ROOT%\usr\bin\perl.exe"

set "MISSING="
if not defined FAE_CMAKE (
  echo CMake with the Visual Studio generators not found ^(it builds libaom, the AVIF encoder^). One of:
  echo   MSYS2:  pacman -S mingw-w64-ucrt-x86_64-cmake
  echo   winget install Kitware.CMake
  echo   the C++ CMake tools for Windows component in the Visual Studio Installer
  set MISSING=1
)
if not defined FAE_PERL (
  echo Perl not found ^(libaom's build needs it^). One of:
  echo   MSYS2:  pacman -S perl
  echo   winget install StrawberryPerl.StrawberryPerl
  set MISSING=1
)
if defined MISSING exit /b 1
set "CMAKE=%FAE_CMAKE%"
set "PERL=%FAE_PERL%"
echo CMake: %CMAKE%
echo Perl: %PERL%
exit /b 0

:try_cmake
if defined FAE_CMAKE goto :eof
if not exist "%~1" goto :eof
rem MSYS2's own usr\bin\cmake (a POSIX build) has no Visual Studio generators: skipped
"%~1" --help 2>nul | findstr /c:"Visual Studio 1" >nul || goto :eof
set "FAE_CMAKE=%~1"
goto :eof

:try_perl
if defined FAE_PERL goto :eof
if not exist "%~1" goto :eof
"%~1" -e "exit 0" >nul 2>nul || goto :eof
set "FAE_PERL=%~1"
goto :eof
