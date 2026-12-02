//! "Install Stream Deck plugin" (Settings → General): the plugin ships inside the app
//! (streamdeck/ → assets/xtreme-cast.streamDeckPlugin, made by streamdeck/make-images.ps1). Opening the
//! file hands it to the Stream Deck app, which installs it.
#[cfg(target_os = "windows")]
const PLUGIN: &[u8] = include_bytes!("../assets/xtreme-cast.streamDeckPlugin");

/// Writes the plugin next to the app's data and opens it. Returns what to tell the person.
pub fn install() -> String {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let dir = std::env::var_os("APPDATA").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir).join("Xtreme Cast");
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("Xtreme Cast Studio.streamDeckPlugin");
        if let Err(e) = std::fs::write(&file, PLUGIN) { return format!("Couldn't save the plugin: {e}"); }
        match std::process::Command::new("explorer.exe").arg(&file).creation_flags(0x0800_0000).spawn() {
            Ok(_) => format!("Opening it in Stream Deck… If nothing happens, install the Stream Deck app from Elgato, then press this again. (Saved at {})", file.display()),
            Err(e) => format!("Couldn't open the plugin: {e}"),
        }
    }
    #[cfg(not(target_os = "windows"))]
    { "The Stream Deck plugin installs from Xtreme Cast on your PC.".to_string() }
}
