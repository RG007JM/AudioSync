@echo off
setlocal
cd /d "%~dp0"
where cargo >nul 2>nul
if errorlevel 1 (
    echo Rust/Cargo is required for the one-time build.
    echo Install Rust from https://rustup.rs/ and restart this script.
    echo Use the default MSVC toolchain and install Visual Studio C++ Build Tools if prompted.
    goto fail
)
echo Running regression tests...
cargo test --lib
if errorlevel 1 goto fail
echo Building release executable...
cargo build --release --bin audiosync
if errorlevel 1 goto fail
if not exist dist mkdir dist
copy /y "target\release\audiosync.exe" "dist\AudioSync.exe" >nul
if errorlevel 1 goto fail
if not exist dist\bin mkdir dist\bin
if exist bin\ffmpeg.exe copy /y bin\ffmpeg.exe dist\bin\ffmpeg.exe >nul
if exist bin\ffprobe.exe copy /y bin\ffprobe.exe dist\bin\ffprobe.exe >nul
if exist bin\LICENSE.txt copy /y bin\LICENSE.txt dist\bin\LICENSE.txt >nul
copy /y bin\README.txt dist\bin\README.txt >nul
copy /y README.md dist\README.md >nul
copy /y THIRD_PARTY.md dist\THIRD_PARTY.md >nul
echo Build complete: dist\AudioSync.exe
echo FFmpeg and FFprobe must be on PATH or in dist\bin.
pause
exit /b 0
:fail
echo Build did not complete. Review the error above.
pause
exit /b 1
