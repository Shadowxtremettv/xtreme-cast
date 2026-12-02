@echo off
rem Builds the Xtreme Cast Android app (.apk) with the Dioxus CLI.
rem Java, the Android SDK and NDK live in C:\android (see C:\android\install-dx.cmd for the dx install).
rem Then: powershell -File android-patch.ps1 -Version X.Y.Z  and  C:\android\apk-release.cmd X.Y.Z
call "C:\Program Files (x86)\Microsoft Visual Studio\18\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul
set "JAVA_HOME=C:\android\jdk"
set "ANDROID_HOME=C:\android\sdk"
set "ANDROID_SDK_ROOT=C:\android\sdk"
set "ANDROID_NDK_HOME=C:\android\sdk\ndk\27.3.13750724"
set "NDK_HOME=%ANDROID_NDK_HOME%"
set "PATH=%JAVA_HOME%\bin;%ANDROID_HOME%\platform-tools;%PATH%"
cd /d "%~dp0"
rem android-patch.ps1 leaves the Xtreme Cast PNG launcher icons in the generated project; dx then writes its own
rem .webp ones next to them and Gradle stops on "Duplicate resources". Clear them first (the patch puts them back).
for /d %%d in ("%~dp0target\dx\xtreme-cast\release\android\app\app\src\main\res\mipmap-*") do del /q "%%d\ic_launcher*" 2>nul
dx bundle --platform android --release --no-default-features --features mobile %*
if errorlevel 1 exit /b 1
rem dx (0.6) with this cargo can finish without linking a new native library and package the old one.
rem So link it ourselves as a shared library and put it in the Android project.
call "%~dp0cargo-android.cmd" || exit /b 1
copy /y "%~dp0target\aarch64-linux-android\release\xtreme-cast" "%~dp0target\dx\xtreme-cast\release\android\app\app\src\main\jniLibs\arm64-v8a\libdioxusmain.so" >nul || exit /b 1
echo Native library updated in the Android project.
