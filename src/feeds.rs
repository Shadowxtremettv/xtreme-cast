//! Live video from other apps on this PC (or network): Spout2 senders (VTuber apps like VSeeFace, VTube
//! Studio, TouchDesigner…, with transparency) and NDI sources (other PCs, phones, OBS with NDI). Each feed's
//! newest picture is kept and served to the stream's compositor on a local port as a steady picture stream
//! (QOI, like the overlays), so transparency comes through.
//!
//! Spout2: the sender shares a DirectX 11 texture and describes it in shared memory ("SpoutSenderNames" lists
//! the senders; a map named after each sender holds its texture handle, size and format). We open the shared
//! texture on our own DirectX device and copy each frame out.
//! NDI: uses the NDI runtime if it's installed (NDI Tools / the free NDI Runtime; Xtreme Cast doesn't bundle
//! it). Without it, NDI sources say so.
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum FeedKind { Spout(String), Ndi(String) }

/// One feed for the compositor: a key (unique per source) and what to receive. Pictures come in their own
/// size; the compositor scales them to the layer.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct FeedSpec { pub key: String, pub kind: FeedKind }

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> { m.lock().unwrap_or_else(std::sync::PoisonError::into_inner) }

// ---- What's there to pick ----

/// Spout senders running right now (names).
#[cfg(target_os = "windows")]
pub fn spout_senders() -> Vec<String> { spout::senders() }
#[cfg(not(target_os = "windows"))]
pub fn spout_senders() -> Vec<String> { vec![] }

/// NDI sources seen on the network (waits up to `wait_ms` for them to show up), or why there are none.
#[cfg(target_os = "windows")]
pub fn ndi_sources(wait_ms: u32) -> Result<Vec<String>, String> { ndi::sources(wait_ms) }
#[cfg(not(target_os = "windows"))]
pub fn ndi_sources(_wait_ms: u32) -> Result<Vec<String>, String> { Err("NDI is Windows-only in Xtreme Cast".into()) }

// ---- Running feeds ----

struct Running { spec: FeedSpec, port: u16, alive: Arc<std::sync::atomic::AtomicBool> }

fn running() -> &'static Mutex<Vec<Running>> { static R: OnceLock<Mutex<Vec<Running>>> = OnceLock::new(); R.get_or_init(Default::default) }
fn wants() -> &'static Mutex<HashMap<usize, Vec<FeedSpec>>> { static W: OnceLock<Mutex<HashMap<usize, Vec<FeedSpec>>>> = OnceLock::new(); W.get_or_init(Default::default) }

/// Like overlay::sync_for: the feeds one user (0 main stream, 1 vertical, 2 preview) needs; feeds any user
/// needs keep running. Returns each feed's local port.
pub fn sync_for(owner: usize, want: &[FeedSpec], fps: u32) -> HashMap<String, u16> {
    let all: Vec<FeedSpec> = { let mut w = lock(wants()); w.insert(owner, want.to_vec()); let mut v: Vec<FeedSpec> = vec![]; for l in w.values() { for s in l { if !v.contains(s) { v.push(s.clone()); } } } v };
    let ports = sync(&all, fps);
    want.iter().filter_map(|s| ports.get(&s.key).map(|p| (s.key.clone(), *p))).collect()
}

/// One user is done with its feeds.
pub fn release(owner: usize) {
    let all: Vec<FeedSpec> = { let mut w = lock(wants()); w.remove(&owner); let mut v: Vec<FeedSpec> = vec![]; for l in w.values() { for s in l { if !v.contains(s) { v.push(s.clone()); } } } v };
    let _ = sync(&all, 30);
}

fn sync(want: &[FeedSpec], fps: u32) -> HashMap<String, u16> {
    let mut r = lock(running());
    r.retain(|x| { let keep = want.contains(&x.spec); if !keep { x.alive.store(false, std::sync::atomic::Ordering::Relaxed); } keep });
    for s in want {
        if r.iter().any(|x| &x.spec == s) { continue; }
        if let Some(x) = start(s.clone(), fps) { r.push(x); }
    }
    r.iter().map(|x| (x.spec.key.clone(), x.port)).collect()
}

/// A feed: a receiver thread keeping the newest picture (QOI-encoded), and a server thread sending it to the
/// compositor at a steady rate.
fn start(spec: FeedSpec, fps: u32) -> Option<Running> {
    use std::io::Write;
    use std::sync::atomic::Ordering;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").ok()?;
    let port = listener.local_addr().ok()?.port();
    let alive = Arc::new(std::sync::atomic::AtomicBool::new(true));
    // A clear 16×16 picture until the first frame arrives (or while the sender is gone).
    let latest: Arc<Mutex<Arc<Vec<u8>>>> = Arc::new(Mutex::new(Arc::new(crate::overlay::qoi_encode(&vec![0u8; 16 * 16 * 4], 16, 16))));
    {
        let (latest, alive, kind) = (latest.clone(), alive.clone(), spec.kind.clone());
        let _ = std::thread::Builder::new().name("feed-recv".into()).spawn(move || receive(kind, latest, alive, fps));
    }
    {
        let (latest, alive) = (latest.clone(), alive.clone());
        let _ = std::thread::Builder::new().name("feed-serve".into()).spawn(move || {
            let _ = listener.set_nonblocking(true);
            while alive.load(Ordering::Relaxed) {
                let Ok((mut sock, _)) = listener.accept() else { std::thread::sleep(std::time::Duration::from_millis(100)); continue };
                let _ = sock.set_nonblocking(false);
                let _ = sock.set_nodelay(true);
                let start = std::time::Instant::now();
                let mut n: u64 = 0;
                while alive.load(Ordering::Relaxed) {
                    let due = start + std::time::Duration::from_secs_f64(n as f64 / fps.max(1) as f64);
                    let now = std::time::Instant::now();
                    if due > now { std::thread::sleep(due - now); }
                    n += 1;
                    let f = lock(&latest).clone();
                    if sock.write_all(&f).is_err() { break; }
                }
            }
        });
    }
    Some(Running { spec, port, alive })
}

#[cfg(target_os = "windows")]
fn receive(kind: FeedKind, latest: Arc<Mutex<Arc<Vec<u8>>>>, alive: Arc<std::sync::atomic::AtomicBool>, fps: u32) {
    let put = |rgba: &[u8], w: u32, h: u32| { *lock(&latest) = Arc::new(crate::overlay::qoi_encode(rgba, w, h)); };
    let on = || alive.load(std::sync::atomic::Ordering::Relaxed);
    match kind {
        FeedKind::Spout(name) => spout::receive(&name, &on, &put, fps),
        FeedKind::Ndi(name) => ndi::receive(&name, &on, &put),
    }
}
#[cfg(not(target_os = "windows"))]
fn receive(_kind: FeedKind, _latest: Arc<Mutex<Arc<Vec<u8>>>>, _alive: Arc<std::sync::atomic::AtomicBool>, _fps: u32) {}

// ---- Spout2 ----

#[cfg(target_os = "windows")]
mod spout {
    use windows::Win32::Foundation::{HANDLE, HMODULE};
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
    use windows::Win32::Graphics::Direct3D11::*;
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_ABANDONED, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{OpenMutexW, ReleaseMutex, WaitForSingleObject};
    use windows_sys::Win32::System::Memory::{MapViewOfFile, OpenFileMappingA, UnmapViewOfFile, VirtualQuery, FILE_MAP_READ, MEMORY_BASIC_INFORMATION, MEMORY_MAPPED_VIEW_ADDRESS};

    const NAME_LEN: usize = 256;      // SpoutMaxSenderNameLen
    const MAX_SENDERS: usize = 64;    // Spout's default (registry "MaxSenders")

    /// Reads up to `max` bytes of a named shared memory map (Spout's maps have no header).
    fn read_map(name: &str, max: usize) -> Option<Vec<u8>> {
        let cname = std::ffi::CString::new(name).ok()?;
        unsafe {
            let h = OpenFileMappingA(FILE_MAP_READ, 0, cname.as_ptr() as *const u8);
            if h.is_null() { return None; }
            let view: MEMORY_MAPPED_VIEW_ADDRESS = MapViewOfFile(h, FILE_MAP_READ, 0, 0, 0);
            if view.Value.is_null() { CloseHandle(h); return None; }
            // Never read past the mapped region (its size isn't stored anywhere).
            let mut mbi: MEMORY_BASIC_INFORMATION = std::mem::zeroed();
            let got = VirtualQuery(view.Value, &mut mbi, std::mem::size_of::<MEMORY_BASIC_INFORMATION>());
            let size = if got == 0 { 0 } else { mbi.RegionSize.min(max) };
            let data = std::slice::from_raw_parts(view.Value as *const u8, size).to_vec();
            UnmapViewOfFile(view);
            CloseHandle(h);
            Some(data)
        }
    }

    pub fn senders() -> Vec<String> {
        let Some(buf) = read_map("SpoutSenderNames", NAME_LEN * MAX_SENDERS) else { return vec![] };
        let mut out = vec![];
        for slot in buf.chunks(NAME_LEN) {
            if slot.first().copied().unwrap_or(0) == 0 { break; }
            let end = slot.iter().position(|b| *b == 0).unwrap_or(slot.len());
            let n = String::from_utf8_lossy(&slot[..end]).to_string();
            if !n.is_empty() && !out.contains(&n) { out.push(n); }
        }
        out
    }

    /// A sender's SharedTextureInfo: (share handle, width, height, DXGI format).
    fn info(name: &str) -> Option<(u32, u32, u32, u32)> {
        let b = read_map(name, 280)?;
        if b.len() < 16 { return None; }
        let u = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let (h, w, ht, f) = (u(0), u(4), u(8), u(12));
        if h == 0 || w == 0 || ht == 0 || w > 8192 || ht > 8192 { return None; }
        Some((h, w, ht, f))
    }

    pub fn receive(name: &str, on: &dyn Fn() -> bool, put: &dyn Fn(&[u8], u32, u32), fps: u32) {
        let mut device: Option<ID3D11Device> = None;
        let mut ctx: Option<ID3D11DeviceContext> = None;
        let made = unsafe { D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut ctx)) };
        let (Ok(()), Some(device), Some(ctx)) = (made, device, ctx) else { crate::engine::log("spout: no DirectX 11 device"); return };
        let frame = std::time::Duration::from_secs_f64(1.0 / fps.clamp(5, 60) as f64);
        // The opened shared texture and our CPU-readable copy, for the current handle.
        let mut cur: Option<(u32, ID3D11Texture2D, ID3D11Texture2D, u32, u32, DXGI_FORMAT)> = None;
        let mut rgba: Vec<u8> = Vec::new();
        // The sender's "<name>_mutex": held while it draws into the texture, so we copy between frames.
        let mname: Vec<u16> = format!("{name}_mutex").encode_utf16().chain(std::iter::once(0)).collect();
        let mut mutex: Option<windows_sys::Win32::Foundation::HANDLE> = None;
        while on() {
            let t0 = std::time::Instant::now();
            if mutex.is_none() {
                let m = unsafe { OpenMutexW(0x0010_0000 /* SYNCHRONIZE */, 0, mname.as_ptr()) };
                if !m.is_null() { mutex = Some(m); }
            }
            let Some((handle, w, h, _fmt)) = info(name) else {
                // Sender closed (or not started yet): show nothing, look again shortly.
                if cur.take().is_some() { put(&vec![0u8; 16 * 16 * 4], 16, 16); }
                if let Some(m) = mutex.take() { unsafe { CloseHandle(m); } }
                std::thread::sleep(std::time::Duration::from_millis(500));
                continue;
            };
            if cur.as_ref().map(|c| c.0 != handle || c.3 != w || c.4 != h).unwrap_or(true) {
                cur = None;
                let mut opened: Option<ID3D11Texture2D> = None;
                let ok = unsafe { device.OpenSharedResource(HANDLE(handle as usize as *mut core::ffi::c_void), &mut opened) };
                let (Ok(()), Some(shared)) = (ok, opened) else { std::thread::sleep(std::time::Duration::from_millis(500)); continue };
                let mut desc = D3D11_TEXTURE2D_DESC::default();
                unsafe { shared.GetDesc(&mut desc) };
                let fmt = desc.Format;
                desc.Usage = D3D11_USAGE_STAGING;
                desc.BindFlags = 0;
                desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
                desc.MiscFlags = 0;
                desc.MipLevels = 1;
                desc.ArraySize = 1;
                desc.SampleDesc = DXGI_SAMPLE_DESC { Count: 1, Quality: 0 };
                let mut staging: Option<ID3D11Texture2D> = None;
                if unsafe { device.CreateTexture2D(&desc, None, Some(&mut staging)) }.is_err() { std::thread::sleep(std::time::Duration::from_millis(500)); continue; }
                let Some(staging) = staging else { continue };
                cur = Some((handle, shared, staging, desc.Width, desc.Height, fmt));
            }
            let Some((_, shared, staging, tw, th, fmt)) = cur.as_ref() else { continue };
            let bgra = matches!(*fmt, DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB | DXGI_FORMAT_B8G8R8X8_UNORM | DXGI_FORMAT_B8G8R8A8_TYPELESS);
            let rgba_in = matches!(*fmt, DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB | DXGI_FORMAT_R8G8B8A8_TYPELESS);
            if !bgra && !rgba_in { crate::engine::log(&format!("spout: unsupported texture format {}", fmt.0)); std::thread::sleep(std::time::Duration::from_secs(2)); continue; }
            let opaque = *fmt == DXGI_FORMAT_B8G8R8X8_UNORM;
            // Wait briefly for the sender to finish its frame (like Spout's own receivers); skip this one if it doesn't.
            let locked = match mutex { Some(m) => { let r = unsafe { WaitForSingleObject(m, 67) }; if r == WAIT_OBJECT_0 || r == WAIT_ABANDONED { Some(m) } else { None } } None => None };
            if mutex.is_some() && locked.is_none() { continue; }
            unsafe { ctx.CopyResource(staging, shared); }
            if let Some(m) = locked { unsafe { ReleaseMutex(m); } }
            unsafe {
                let mut m = D3D11_MAPPED_SUBRESOURCE::default();
                if ctx.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut m)).is_ok() {
                    let (w, h) = (*tw as usize, *th as usize);
                    rgba.resize(w * h * 4, 0);
                    for y in 0..h {
                        let row = std::slice::from_raw_parts((m.pData as *const u8).add(y * m.RowPitch as usize), w * 4);
                        let out = &mut rgba[y * w * 4..(y + 1) * w * 4];
                        if bgra { for x in 0..w { let i = x * 4; out[i] = row[i + 2]; out[i + 1] = row[i + 1]; out[i + 2] = row[i]; out[i + 3] = if opaque { 255 } else { row[i + 3] }; } }
                        else { out.copy_from_slice(row); }
                    }
                    ctx.Unmap(staging, 0);
                    put(&rgba, *tw, *th);
                }
            }
            let spent = t0.elapsed();
            if spent < frame { std::thread::sleep(frame - spent); }
        }
        if let Some(m) = mutex { unsafe { CloseHandle(m); } }
    }
}

// ---- NDI ----

#[cfg(target_os = "windows")]
mod ndi {
    use std::ffi::{c_char, c_void, CStr, CString};

    #[repr(C)] struct FindCreate { show_local_sources: bool, p_groups: *const c_char, p_extra_ips: *const c_char }
    #[repr(C)] #[derive(Clone, Copy)] struct Source { p_ndi_name: *const c_char, p_url_address: *const c_char }
    #[repr(C)] struct RecvCreateV3 { source_to_connect_to: Source, color_format: i32, bandwidth: i32, allow_video_fields: bool, p_ndi_recv_name: *const c_char }
    #[repr(C)] struct VideoFrameV2 {
        xres: i32, yres: i32, fourcc: u32, frame_rate_n: i32, frame_rate_d: i32, picture_aspect_ratio: f32,
        frame_format_type: i32, timecode: i64, p_data: *mut u8, line_stride_in_bytes: i32, p_metadata: *const c_char, timestamp: i64,
    }

    const COLOR_RGBX_RGBA: i32 = 2;
    const BANDWIDTH_HIGHEST: i32 = 100;
    const FRAME_VIDEO: i32 = 1;
    const FOURCC_RGBX: u32 = u32::from_le_bytes(*b"RGBX");
    const FOURCC_RGBA: u32 = u32::from_le_bytes(*b"RGBA");

    struct Lib {
        find_create_v2: unsafe extern "C" fn(*const FindCreate) -> *mut c_void,
        find_destroy: unsafe extern "C" fn(*mut c_void),
        find_wait_for_sources: unsafe extern "C" fn(*mut c_void, u32) -> bool,
        find_get_current_sources: unsafe extern "C" fn(*mut c_void, *mut u32) -> *const Source,
        recv_create_v3: unsafe extern "C" fn(*const RecvCreateV3) -> *mut c_void,
        recv_destroy: unsafe extern "C" fn(*mut c_void),
        recv_capture_v2: unsafe extern "C" fn(*mut c_void, *mut VideoFrameV2, *mut c_void, *mut c_void, u32) -> i32,
        recv_free_video_v2: unsafe extern "C" fn(*mut c_void, *const VideoFrameV2),
    }
    unsafe impl Send for Lib {}
    unsafe impl Sync for Lib {}

    /// The NDI runtime, loaded once (it's installed with NDI Tools or the NDI Runtime).
    fn lib() -> Result<&'static Lib, String> {
        static L: std::sync::OnceLock<Result<Lib, String>> = std::sync::OnceLock::new();
        L.get_or_init(load).as_ref().map_err(|e| e.clone())
    }

    fn load() -> Result<Lib, String> {
        use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
        const DLL: &str = "Processing.NDI.Lib.x64.dll";
        let mut tries: Vec<std::path::PathBuf> = vec![];
        for v in ["NDI_RUNTIME_DIR_V6", "NDI_RUNTIME_DIR_V5", "NDI_RUNTIME_DIR_V4"] { if let Some(d) = std::env::var_os(v) { tries.push(std::path::PathBuf::from(d).join(DLL)); } }
        tries.push(std::path::PathBuf::from(DLL));
        let module = tries.iter().find_map(|p| {
            let w: Vec<u16> = p.as_os_str().to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
            let m = unsafe { LoadLibraryW(w.as_ptr()) };
            if m.is_null() { None } else { Some(m) }
        }).ok_or("NDI isn't installed on this PC. Install the free NDI Tools (or NDI Runtime) from ndi.video, then restart Xtreme Cast.")?;
        macro_rules! sym { ($n:literal) => {{
            let p = unsafe { GetProcAddress(module, concat!($n, "\0").as_ptr()) };
            match p { Some(f) => unsafe { std::mem::transmute(f) }, None => return Err(format!("This NDI runtime is too old (no {}). Update NDI Tools.", $n)) }
        }}; }
        let init: unsafe extern "C" fn() -> bool = sym!("NDIlib_initialize");
        if !unsafe { init() } { return Err("NDI couldn't start on this PC (its CPU may be unsupported).".into()); }
        Ok(Lib {
            find_create_v2: sym!("NDIlib_find_create_v2"),
            find_destroy: sym!("NDIlib_find_destroy"),
            find_wait_for_sources: sym!("NDIlib_find_wait_for_sources"),
            find_get_current_sources: sym!("NDIlib_find_get_current_sources"),
            recv_create_v3: sym!("NDIlib_recv_create_v3"),
            recv_destroy: sym!("NDIlib_recv_destroy"),
            recv_capture_v2: sym!("NDIlib_recv_capture_v2"),
            recv_free_video_v2: sym!("NDIlib_recv_free_video_v2"),
        })
    }

    pub fn sources(wait_ms: u32) -> Result<Vec<String>, String> {
        let l = lib()?;
        unsafe {
            let fc = FindCreate { show_local_sources: true, p_groups: std::ptr::null(), p_extra_ips: std::ptr::null() };
            let f = (l.find_create_v2)(&fc);
            if f.is_null() { return Err("NDI couldn't look for sources.".into()); }
            let start = std::time::Instant::now();
            while start.elapsed().as_millis() < wait_ms as u128 { (l.find_wait_for_sources)(f, 250); }
            let mut n = 0u32;
            let p = (l.find_get_current_sources)(f, &mut n);
            let mut out = vec![];
            if !p.is_null() { for i in 0..n as usize { let s = *p.add(i); if !s.p_ndi_name.is_null() { out.push(CStr::from_ptr(s.p_ndi_name).to_string_lossy().to_string()); } } }
            (l.find_destroy)(f);
            Ok(out)
        }
    }

    pub fn receive(name: &str, on: &dyn Fn() -> bool, put: &dyn Fn(&[u8], u32, u32)) {
        let Ok(l) = lib() else { return };
        let (Ok(cname), Ok(rname)) = (CString::new(name), CString::new("Xtreme Cast")) else { return };
        let mut rgba: Vec<u8> = Vec::new();
        while on() {
            let rc = RecvCreateV3 { source_to_connect_to: Source { p_ndi_name: cname.as_ptr(), p_url_address: std::ptr::null() }, color_format: COLOR_RGBX_RGBA, bandwidth: BANDWIDTH_HIGHEST, allow_video_fields: false, p_ndi_recv_name: rname.as_ptr() };
            let r = unsafe { (l.recv_create_v3)(&rc) };
            if r.is_null() { std::thread::sleep(std::time::Duration::from_secs(1)); continue; }
            let mut quiet = std::time::Instant::now();
            while on() {
                let mut v: VideoFrameV2 = unsafe { std::mem::zeroed() };
                let t = unsafe { (l.recv_capture_v2)(r, &mut v, std::ptr::null_mut(), std::ptr::null_mut(), 500) };
                if t == FRAME_VIDEO {
                    quiet = std::time::Instant::now();
                    let (w, h) = (v.xres.max(0) as usize, v.yres.max(0) as usize);
                    if w > 0 && h > 0 && w <= 8192 && h <= 8192 && !v.p_data.is_null() && (v.fourcc == FOURCC_RGBA || v.fourcc == FOURCC_RGBX) {
                        let stride = if v.line_stride_in_bytes > 0 { v.line_stride_in_bytes as usize } else { w * 4 };
                        rgba.resize(w * h * 4, 0);
                        for y in 0..h {
                            let row = unsafe { std::slice::from_raw_parts(v.p_data.add(y * stride), w * 4) };
                            rgba[y * w * 4..(y + 1) * w * 4].copy_from_slice(row);
                        }
                        if v.fourcc == FOURCC_RGBX { for px in rgba.chunks_exact_mut(4) { px[3] = 255; } }
                        put(&rgba, w as u32, h as u32);
                    }
                    unsafe { (l.recv_free_video_v2)(r, &v) };
                }
                // Nothing for a while (source gone): reconnect.
                if quiet.elapsed().as_secs() > 10 { break; }
            }
            unsafe { (l.recv_destroy)(r) };
        }
    }
}
