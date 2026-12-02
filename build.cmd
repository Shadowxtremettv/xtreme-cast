@echo off
rem Builds StreamCast.exe with the Visual Studio Build Tools environment (the Insiders install lacks the C runtime libs).
call "C:\Program Files (x86)\Microsoft Visual Studio\18\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul
cd /d "%~dp0"
cargo build --release %*
