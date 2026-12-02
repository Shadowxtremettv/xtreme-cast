# After `dx bundle` (build-android.cmd) and before C:\android\apk-release.cmd <version>:
# dx regenerates the Android project every build, so this puts back what Xtreme Cast needs:
#  - the app version (Android only installs a higher versionCode as an update)
#  - camera + microphone permissions (going live from the phone)
#  - minimum Android 8 (API 26: camera into the hardware encoder, AAudio)
param([Parameter(Mandatory = $true)][string]$Version)
$ErrorActionPreference = "Stop"
$app = Join-Path $PSScriptRoot "target\dx\xtreme-cast\release\android\app\app"
$parts = $Version.Split(".") | ForEach-Object { [int]$_ }
$code = $parts[0] * 10000 + $parts[1] * 100 + $parts[2]
$gradle = Join-Path $app "build.gradle.kts"
$g = Get-Content $gradle -Raw
$g = $g -replace 'versionCode = \d+', "versionCode = $code"
$g = $g -replace 'versionName = "[^"]*"', "versionName = `"$Version`""
$g = $g -replace 'minSdk = \d+', 'minSdk = 26'
Set-Content $gradle $g -NoNewline
$manifest = Join-Path $app "src\main\AndroidManifest.xml"
$m = Get-Content $manifest -Raw
foreach ($p in "android.permission.CAMERA", "android.permission.RECORD_AUDIO") {
  if ($m -notmatch [regex]::Escape($p)) { $m = $m -replace '(<uses-permission android:name="android.permission.INTERNET" />)', "`$1`n    <uses-permission android:name=`"$p`" />" }
}
if ($m -notmatch 'android.hardware.camera') { $m = $m -replace '(<application )', "<uses-feature android:name=`"android.hardware.camera`" android:required=`"false`" />`n    `$1" }
Set-Content $manifest $m -NoNewline
Write-Output "Android project patched: version $Version ($code), camera + microphone, minSdk 26"
# The Xtreme Cast launcher icon (rendered by assets\icon\render-icons.mjs) in place of dx's default Android one.
$icons = Join-Path $PSScriptRoot "assets\icon\android"
$res = Join-Path $app "src\main\res"
Get-ChildItem $res -Directory -Filter "mipmap-*" | ForEach-Object { Get-ChildItem $_.FullName -Filter "ic_launcher*" | Remove-Item -Force }
Get-ChildItem $icons -Directory | ForEach-Object {
  $dest = Join-Path $res $_.Name
  New-Item -ItemType Directory -Force $dest | Out-Null
  Copy-Item (Join-Path $_.FullName "*") $dest -Force
}
$m = Get-Content $manifest -Raw
if ($m -notmatch 'android:roundIcon') { $m = $m -replace 'android:icon="@mipmap/ic_launcher"', 'android:icon="@mipmap/ic_launcher" android:roundIcon="@mipmap/ic_launcher_round"' }
Set-Content $manifest $m -NoNewline
Write-Output "Xtreme Cast launcher icon copied in"
