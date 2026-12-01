@echo off
cd /d "%~dp0"
cargo test --lib
set code=%errorlevel%
pause
exit /b %code%
