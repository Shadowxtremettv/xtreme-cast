@echo off
rem Runs the automated tests (one at a time: some tests point APPDATA / OBS folders at temp dirs).
call "C:\Program Files (x86)\Microsoft Visual Studio\18\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul
cd /d "%~dp0"
cargo test --release -- --test-threads=1 %*
