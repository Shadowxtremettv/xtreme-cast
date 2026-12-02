@echo off
rem Builds the Android native library straight with cargo (shows linker errors that dx can hide).
call "C:\Program Files (x86)\Microsoft Visual Studio\18\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul
set "NDK=C:\android\sdk\ndk\27.3.13750724"
set "TC=%NDK%\toolchains\llvm\prebuilt\windows-x86_64\bin"
set "ANDROID_NDK_HOME=%NDK%"
set "CC_aarch64_linux_android=%TC%\aarch64-linux-android26-clang.cmd"
set "CXX_aarch64_linux_android=%TC%\aarch64-linux-android26-clang++.cmd"
set "AR_aarch64_linux_android=%TC%\llvm-ar.exe"
set "CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=%TC%\aarch64-linux-android26-clang.cmd"
cd /d "%~dp0"
cargo rustc --release --target aarch64-linux-android --no-default-features --features mobile --bin xtreme-cast %* -- -C link-arg=-shared -C link-arg=-Wl,-soname,libdioxusmain.so
