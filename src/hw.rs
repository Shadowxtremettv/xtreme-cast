//! Graphics card detection, from the Windows registry (fast; no extra process). Used to pick Lite mode on
//! machines without a real GPU (basic display adapters, VMs, Remote Desktop only) and to offer NVIDIA NVENC
//! encoders (H.264, HEVC, AV1) when an NVIDIA card is present.

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Gpu { pub name: String, pub vram_mb: u64, pub vendor_id: u32, pub device_id: u32, pub driver: String }

/// Display adapters that aren't real GPUs: rendering on them falls back to the CPU.
const SOFTWARE: [&str; 9] = ["microsoft basic", "microsoft remote", "remote display", "matrox g200", "aspeed", "hyper-v", "vmware svga", "virtualbox", "citrix"];

pub fn is_hardware(g: &Gpu) -> bool { let n = g.name.to_lowercase(); !SOFTWARE.iter().any(|s| n.contains(s)) }

#[cfg(target_os = "windows")]
pub fn gpus() -> Vec<Gpu> {
    use winreg::{enums::HKEY_LOCAL_MACHINE, RegKey};
    const CLASS: &str = r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";
    let Ok(root) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(CLASS) else { return vec![] };
    let mut out = vec![];
    for sub in root.enum_keys().flatten() {
        if !sub.chars().all(|c| c.is_ascii_digit()) { continue; }
        let Ok(k) = root.open_subkey(&sub) else { continue };
        let Ok(name) = k.get_value::<String, _>("DriverDesc") else { continue };
        let vram = k.get_value::<u64, _>("HardwareInformation.qwMemorySize").ok()
            .or_else(|| k.get_value::<u32, _>("HardwareInformation.MemorySize").ok().map(|v| v as u64))
            .or_else(|| k.get_raw_value("HardwareInformation.MemorySize").ok().and_then(|v| v.bytes.get(..4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as u64)))
            .unwrap_or(0);
        // "PCI\VEN_10DE&DEV_2786…" → vendor and device ids.
        let mid = k.get_value::<String, _>("MatchingDeviceId").unwrap_or_default().to_lowercase();
        let hex = |tag: &str| mid.split(tag).nth(1).and_then(|r| u32::from_str_radix(r.get(..4).unwrap_or(""), 16).ok()).unwrap_or(0);
        let driver = k.get_value::<String, _>("DriverVersion").unwrap_or_default();
        if !out.iter().any(|g: &Gpu| g.name == name) { out.push(Gpu { name, vram_mb: vram / 1_048_576, vendor_id: hex("ven_"), device_id: hex("dev_"), driver }); }
    }
    out
}
#[cfg(not(target_os = "windows"))]
pub fn gpus() -> Vec<Gpu> { vec![] }

/// The NVIDIA card's name, if there is one (NVENC encoders).
pub fn nvidia(g: &[Gpu]) -> Option<String> { g.iter().find(|x| x.name.to_lowercase().contains("nvidia")).map(|x| x.name.clone()) }
/// AV1 encoding needs an RTX 40-series (Ada) or newer.
pub fn nvidia_av1(name: &str) -> bool { let n = name.to_lowercase(); ["rtx 40", "rtx 50", "rtx 2000 ada", "rtx 4000 ada", "rtx 5000 ada", "rtx 6000 ada", "l4", "l40"].iter().any(|s| n.contains(s)) }
