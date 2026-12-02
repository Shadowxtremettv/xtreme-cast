// Windows: puts the Xtreme Cast icon (assets/icon/xtreme-cast.ico) and the version details (shown in Explorer's
// Properties and Task Manager) into the exe. rc.exe comes with the Windows SDK; build.cmd and the test scripts run
// inside vcvars64, which puts it on PATH. Without it the exe still builds, just with the plain icon.
fn main() {
    println!("cargo:rerun-if-changed=assets/icon/xtreme-cast.ico");
    println!("cargo:rerun-if-changed=build.rs");
    let target = std::env::var("TARGET").unwrap_or_default();
    if !target.contains("windows-msvc") { return; }
    let root = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let ico = root.join("assets").join("icon").join("xtreme-cast.ico").to_string_lossy().replace('\\', "/");
    let ver = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".into());
    let n: Vec<u32> = ver.split(['.', '-']).take(3).map(|p| p.parse().unwrap_or(0)).chain([0, 0, 0]).take(3).collect();
    let rc = format!(r#"1 ICON "{ico}"
1 VERSIONINFO
FILEVERSION {a},{b},{c},0
PRODUCTVERSION {a},{b},{c},0
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "Atlas"
      VALUE "FileDescription", "Xtreme Cast Studio"
      VALUE "FileVersion", "{ver}"
      VALUE "InternalName", "xtreme-cast"
      VALUE "ProductName", "Xtreme Cast Studio"
      VALUE "ProductVersion", "{ver}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#, a = n[0], b = n[1], c = n[2]);
    let rc_path = out.join("xtreme-cast.rc");
    let res_path = out.join("xtreme-cast.res");
    std::fs::write(&rc_path, rc).expect("write xtreme-cast.rc");
    let ok = std::process::Command::new("rc.exe").arg("/nologo").arg("/fo").arg(&res_path).arg(&rc_path)
        .status().map(|s| s.success()).unwrap_or(false);
    if ok {
        // link.exe takes a compiled .res like any other input
        println!("cargo:rustc-link-arg-bins={}", res_path.display());
    } else {
        println!("cargo:warning=rc.exe isn't available (run inside vcvars64): the exe will have no icon");
    }
}
