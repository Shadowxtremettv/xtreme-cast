//! Going live from the phone (Android): your camera and microphone, straight to Twitch, Kick and YouTube.
//!
//! - Video: the camera (NDK Camera2) draws straight into the hardware H.264 encoder's input surface
//!   (MediaCodec), so frames never pass through the app: light on the battery and the CPU.
//! - Sound: the microphone (AAudio) → the hardware AAC encoder.
//! - Out: our own RTMP / RTMPS sender (rtmp.rs), one connection per platform.
//! Needs Android 8 (API 26) or newer. The app asks for the camera and microphone the first time.
//! Scenes and overlays aren't composited on the phone (that's the PC app): the stream is the camera itself.
#![allow(non_camel_case_types, non_snake_case, dead_code)]
use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use crate::engine::{Plan, State, Status};
use crate::state::DestState as UiDest;
use crate::rtmp::{self, Dest, DestState, Headers, Packet};

type camera_status_t = i32;
type media_status_t = i32;
type aaudio_result_t = i32;
#[repr(C)] struct ACameraIdList { numCameras: i32, cameraIds: *const *const c_char }
#[repr(C)] struct ACameraMetadata_const_entry { tag: u32, kind: u8, count: u32, data: *const c_void }
#[repr(C)] struct ACameraDevice_StateCallbacks { context: *mut c_void, onDisconnected: extern "C" fn(*mut c_void, *mut c_void), onError: extern "C" fn(*mut c_void, *mut c_void, i32) }
#[repr(C)] struct ACameraCaptureSession_stateCallbacks { context: *mut c_void, onClosed: extern "C" fn(*mut c_void, *mut c_void), onReady: extern "C" fn(*mut c_void, *mut c_void), onActive: extern "C" fn(*mut c_void, *mut c_void) }
#[repr(C)] #[derive(Default)] struct AMediaCodecBufferInfo { offset: i32, size: i32, presentationTimeUs: i64, flags: u32 }

#[link(name = "camera2ndk")]
extern "C" {
    fn ACameraManager_create() -> *mut c_void;
    fn ACameraManager_delete(m: *mut c_void);
    fn ACameraManager_getCameraIdList(m: *mut c_void, list: *mut *mut ACameraIdList) -> camera_status_t;
    fn ACameraManager_deleteCameraIdList(list: *mut ACameraIdList);
    fn ACameraManager_getCameraCharacteristics(m: *mut c_void, id: *const c_char, out: *mut *mut c_void) -> camera_status_t;
    fn ACameraMetadata_getConstEntry(md: *const c_void, tag: u32, entry: *mut ACameraMetadata_const_entry) -> camera_status_t;
    fn ACameraMetadata_free(md: *mut c_void);
    fn ACameraManager_openCamera(m: *mut c_void, id: *const c_char, cb: *mut ACameraDevice_StateCallbacks, dev: *mut *mut c_void) -> camera_status_t;
    fn ACameraDevice_close(dev: *mut c_void) -> camera_status_t;
    fn ACameraDevice_createCaptureRequest(dev: *const c_void, template: i32, req: *mut *mut c_void) -> camera_status_t;
    fn ACaptureSessionOutputContainer_create(c: *mut *mut c_void) -> camera_status_t;
    fn ACaptureSessionOutputContainer_free(c: *mut c_void);
    fn ACaptureSessionOutputContainer_add(c: *mut c_void, o: *const c_void) -> camera_status_t;
    fn ACaptureSessionOutput_create(win: *mut c_void, o: *mut *mut c_void) -> camera_status_t;
    fn ACaptureSessionOutput_free(o: *mut c_void);
    fn ACameraOutputTarget_create(win: *mut c_void, t: *mut *mut c_void) -> camera_status_t;
    fn ACameraOutputTarget_free(t: *mut c_void);
    fn ACaptureRequest_addTarget(r: *mut c_void, t: *const c_void) -> camera_status_t;
    fn ACaptureRequest_setEntry_i32(r: *mut c_void, tag: u32, count: u32, data: *const i32) -> camera_status_t;
    fn ACaptureRequest_free(r: *mut c_void);
    fn ACameraDevice_createCaptureSession(dev: *mut c_void, outs: *const c_void, cb: *const ACameraCaptureSession_stateCallbacks, s: *mut *mut c_void) -> camera_status_t;
    fn ACameraCaptureSession_setRepeatingRequest(s: *mut c_void, cb: *mut c_void, n: i32, reqs: *mut *mut c_void, seq: *mut i32) -> camera_status_t;
    fn ACameraCaptureSession_stopRepeating(s: *mut c_void) -> camera_status_t;
    fn ACameraCaptureSession_close(s: *mut c_void);
}
#[link(name = "mediandk")]
extern "C" {
    fn AMediaCodec_createEncoderByType(mime: *const c_char) -> *mut c_void;
    fn AMediaCodec_configure(c: *mut c_void, f: *const c_void, surface: *mut c_void, crypto: *mut c_void, flags: u32) -> media_status_t;
    fn AMediaCodec_createInputSurface(c: *mut c_void, surface: *mut *mut c_void) -> media_status_t;
    fn AMediaCodec_start(c: *mut c_void) -> media_status_t;
    fn AMediaCodec_stop(c: *mut c_void) -> media_status_t;
    fn AMediaCodec_delete(c: *mut c_void) -> media_status_t;
    fn AMediaCodec_dequeueOutputBuffer(c: *mut c_void, info: *mut AMediaCodecBufferInfo, timeout_us: i64) -> isize;
    fn AMediaCodec_getOutputBuffer(c: *mut c_void, idx: usize, size: *mut usize) -> *mut u8;
    fn AMediaCodec_releaseOutputBuffer(c: *mut c_void, idx: usize, render: bool) -> media_status_t;
    fn AMediaCodec_getOutputFormat(c: *mut c_void) -> *mut c_void;
    fn AMediaCodec_dequeueInputBuffer(c: *mut c_void, timeout_us: i64) -> isize;
    fn AMediaCodec_getInputBuffer(c: *mut c_void, idx: usize, size: *mut usize) -> *mut u8;
    fn AMediaCodec_queueInputBuffer(c: *mut c_void, idx: usize, offset: isize, size: usize, time_us: u64, flags: u32) -> media_status_t;
    fn AMediaCodec_signalEndOfInputStream(c: *mut c_void) -> media_status_t;
    fn AMediaFormat_new() -> *mut c_void;
    fn AMediaFormat_delete(f: *mut c_void) -> media_status_t;
    fn AMediaFormat_setInt32(f: *mut c_void, name: *const c_char, v: i32);
    fn AMediaFormat_setString(f: *mut c_void, name: *const c_char, v: *const c_char);
    fn AMediaFormat_getBuffer(f: *mut c_void, name: *const c_char, data: *mut *mut c_void, size: *mut usize) -> bool;
}
#[link(name = "aaudio")]
extern "C" {
    fn AAudio_createStreamBuilder(b: *mut *mut c_void) -> aaudio_result_t;
    fn AAudioStreamBuilder_setDirection(b: *mut c_void, d: i32);
    fn AAudioStreamBuilder_setSampleRate(b: *mut c_void, r: i32);
    fn AAudioStreamBuilder_setChannelCount(b: *mut c_void, n: i32);
    fn AAudioStreamBuilder_setFormat(b: *mut c_void, f: i32);
    fn AAudioStreamBuilder_setSharingMode(b: *mut c_void, m: i32);
    fn AAudioStreamBuilder_openStream(b: *mut c_void, s: *mut *mut c_void) -> aaudio_result_t;
    fn AAudioStreamBuilder_delete(b: *mut c_void) -> aaudio_result_t;
    fn AAudioStream_requestStart(s: *mut c_void) -> aaudio_result_t;
    fn AAudioStream_requestStop(s: *mut c_void) -> aaudio_result_t;
    fn AAudioStream_close(s: *mut c_void) -> aaudio_result_t;
    fn AAudioStream_read(s: *mut c_void, buf: *mut c_void, frames: i32, timeout_ns: i64) -> aaudio_result_t;
    fn AAudioStream_getSampleRate(s: *mut c_void) -> i32;
    fn AAudioStream_getChannelCount(s: *mut c_void) -> i32;
}
#[link(name = "android")]
extern "C" { fn ANativeWindow_release(w: *mut c_void); }

const LENS_FACING: u32 = (8 << 16) + 5;
const AE_TARGET_FPS_RANGE: u32 = (1 << 16) + 5;
const TEMPLATE_RECORD: i32 = 3;
const INFO_TRY_AGAIN_LATER: isize = -1;
const INFO_OUTPUT_FORMAT_CHANGED: isize = -2;
const FLAG_KEY: u32 = 1;
const FLAG_CONFIG: u32 = 2;
const FLAG_EOS: u32 = 4;
const COLOR_FORMAT_SURFACE: i32 = 0x7F00_0789;

fn c(s: &str) -> CString { CString::new(s).unwrap_or_default() }
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> { m.lock().unwrap_or_else(std::sync::PoisonError::into_inner) }

// ---- Permissions (JNI) ----

/// Asks for the camera and microphone if not granted yet, and waits (up to a minute) for the answer.
pub fn ensure_permissions() -> Result<(), String> {
    use jni::objects::{JObject, JValue};
    let ctx = ndk_context::android_context();
    let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) }.map_err(|e| e.to_string())?;
    let mut env = vm.attach_current_thread().map_err(|e| e.to_string())?;
    let activity = unsafe { JObject::from_raw(ctx.context().cast()) };
    let perms = ["android.permission.CAMERA", "android.permission.RECORD_AUDIO"];
    let granted = |env: &mut jni::JNIEnv| -> bool {
        perms.iter().all(|p| {
            let Ok(s) = env.new_string(p) else { return false };
            env.call_method(&activity, "checkSelfPermission", "(Ljava/lang/String;)I", &[JValue::Object(&s)]).and_then(|v| v.i()).map(|v| v == 0).unwrap_or(false)
        })
    };
    if granted(&mut env) { return Ok(()); }
    let arr = env.new_object_array(perms.len() as i32, "java/lang/String", JObject::null()).map_err(|e| e.to_string())?;
    for (i, p) in perms.iter().enumerate() { let s = env.new_string(p).map_err(|e| e.to_string())?; env.set_object_array_element(&arr, i as i32, s).map_err(|e| e.to_string())?; }
    env.call_method(&activity, "requestPermissions", "([Ljava/lang/String;I)V", &[JValue::Object(&arr), JValue::Int(7101)]).map_err(|e| e.to_string())?;
    let until = Instant::now() + Duration::from_secs(60);
    while Instant::now() < until {
        std::thread::sleep(Duration::from_millis(400));
        if granted(&mut env) { return Ok(()); }
    }
    Err("Xtreme Cast needs the camera and microphone to go live from the phone. Allow them in Android Settings → Apps → Xtreme Cast → Permissions.".into())
}

// ---- Running ----

struct Run {
    stop: Arc<AtomicBool>,
    dests: Arc<Mutex<Vec<(crate::state::Platform, Dest)>>>,
    threads: Vec<std::thread::JoinHandle<()>>,
    started: Instant,
}

fn run_cell() -> &'static Mutex<Option<Run>> { static R: OnceLock<Mutex<Option<Run>>> = OnceLock::new(); R.get_or_init(Default::default) }
fn note_cell() -> &'static Mutex<String> { static N: OnceLock<Mutex<String>> = OnceLock::new(); N.get_or_init(Default::default) }
fn frames_cell() -> &'static Mutex<(u64, f64)> { static F: OnceLock<Mutex<(u64, f64)>> = OnceLock::new(); F.get_or_init(Default::default) }

pub fn is_running() -> bool { lock(run_cell()).is_some() }

/// Live status in the same shape as the PC engine's.
pub fn status() -> Status {
    let g = lock(run_cell());
    let Some(r) = g.as_ref() else { return Status::default() };
    let (frames, kbps) = *lock(frames_cell());
    let dests: Vec<(crate::state::Platform, UiDest, String)> = lock(&r.dests).iter().map(|(p, d)| {
        let s = lock(&d.state).clone();
        match s { DestState::Connecting => (*p, UiDest::Connecting, String::new()), DestState::Live => (*p, UiDest::Live, String::new()), DestState::Error(e) => (*p, UiDest::Error, e) }
    }).collect();
    let state = if dests.iter().any(|d| d.1 == UiDest::Live) && frames > 0 { State::Live }
        else if !dests.is_empty() && dests.iter().all(|d| d.1 == UiDest::Error) && r.started.elapsed().as_secs() > 25 { State::Failed(format!("Couldn't go live. {}", dests.iter().map(|d| format!("{}: {}", d.0.label(), d.2)).collect::<Vec<_>>().join("; "))) }
        else { State::Starting };
    Status { state, fps: if frames > 0 { 30.0 } else { 0.0 }, kbps, frames, dropped: 0, encoder: "Phone (MediaCodec)".into(), note: lock(note_cell()).clone(), dests }
}

/// Starts streaming the camera and microphone to the plan's platforms.
pub fn start(plan: Plan, front_camera: bool) -> Result<(), String> {
    if is_running() { return Ok(()); }
    if plan.outputs.is_empty() { return Err("Recording on the phone isn't available; turn on a platform to go live.".into()); }
    ensure_permissions()?;
    // Sizes the phone encoders and cameras all handle.
    let (w, h) = if plan.width.max(plan.height) >= 1920 && plan.width >= plan.height { (1920, 1080) } else { (1280, 720) };
    let fps = 30;
    let vkbps = plan.bitrate.clamp(1000, 8000);
    let akbps = plan.audio_bitrate.clamp(64, 192);
    *lock(note_cell()) = if plan.record.is_some() { "Recording isn't available on the phone; streaming only.".into() } else { "Hold the phone sideways for a horizontal stream.".into() };
    *lock(frames_cell()) = (0, 0.0);
    let headers = Arc::new(Mutex::new(Headers { meta: (w, h, fps as f64, vkbps, akbps, 48000, 2), ..Default::default() }));
    let dests: Vec<(crate::state::Platform, Dest)> = plan.outputs.iter().map(|o| (o.platform.unwrap_or(crate::state::Platform::YouTube), Dest::start(o.url.clone(), headers.clone()))).collect();
    let dests = Arc::new(Mutex::new(dests));
    let stop = Arc::new(AtomicBool::new(false));
    let started = Instant::now();
    let push = { let dests = dests.clone(); move |p: Packet| { for (_, d) in lock(&dests).iter_mut() { d.push(p.clone()); } } };
    // Video: 1080p if the camera can record it, otherwise 720p.
    let sizes: Vec<(u32, u32)> = if (w, h) == (1920, 1080) { vec![(1920, 1080), (1280, 720)] } else { vec![(1280, 720)] };
    let mut vthread = None;
    let mut last_err = String::from("The camera didn't start.");
    for (sw, sh) in sizes {
        { let mut hd = lock(&headers); hd.meta.0 = sw; hd.meta.1 = sh; }
        let (vtx, vrx) = std::sync::mpsc::channel::<Result<(), String>>();
        let t = { let (stop, headers, push) = (stop.clone(), headers.clone(), push.clone());
            std::thread::Builder::new().name("phone-video".into()).spawn(move || video(sw, sh, fps, vkbps, front_camera, stop, headers, push, started, vtx)).map_err(|e| e.to_string())? };
        match vrx.recv_timeout(Duration::from_secs(15)) {
            Ok(Ok(())) => { vthread = Some(t); break; }
            Ok(Err(e)) => { let _ = t.join(); let retry = e.contains("at this size"); last_err = e; if !retry { break; } }
            Err(_) => { stop.store(true, Ordering::Relaxed); break; }
        }
    }
    let Some(vthread) = vthread else {
        stop.store(true, Ordering::Relaxed);
        for (_, d) in lock(&dests).iter() { d.stop(); }
        return Err(last_err);
    };
    let athread = { let (stop, headers, push) = (stop.clone(), headers.clone(), push.clone());
        std::thread::Builder::new().name("phone-audio".into()).spawn(move || audio(akbps, stop, headers, push, started)).map_err(|e| e.to_string())? };
    *lock(run_cell()) = Some(Run { stop, dests, threads: vec![vthread, athread], started });
    Ok(())
}

pub fn stop() {
    let r = lock(run_cell()).take();
    let Some(r) = r else { return };
    r.stop.store(true, Ordering::Relaxed);
    for t in r.threads { let _ = t.join(); }
    for (_, d) in lock(&r.dests).iter() { d.stop(); }
}

extern "C" fn cam_disconnected(_: *mut c_void, _: *mut c_void) {}
extern "C" fn cam_error(_: *mut c_void, _: *mut c_void, _: i32) {}
extern "C" fn sess_cb(_: *mut c_void, _: *mut c_void) {}

/// Camera id facing the wanted way (back by default), or the first camera.
unsafe fn pick_camera(mgr: *mut c_void, front: bool) -> Option<CString> {
    let mut list: *mut ACameraIdList = std::ptr::null_mut();
    if ACameraManager_getCameraIdList(mgr, &mut list) != 0 || list.is_null() { return None; }
    let n = (*list).numCameras.max(0) as usize;
    let ids: Vec<CString> = (0..n).map(|i| CStr::from_ptr(*(*list).cameraIds.add(i)).to_owned()).collect();
    ACameraManager_deleteCameraIdList(list);
    let want = if front { 0u8 } else { 1u8 };
    for id in &ids {
        let mut md = std::ptr::null_mut();
        if ACameraManager_getCameraCharacteristics(mgr, id.as_ptr(), &mut md) != 0 { continue; }
        let mut e = ACameraMetadata_const_entry { tag: 0, kind: 0, count: 0, data: std::ptr::null() };
        let facing = if ACameraMetadata_getConstEntry(md, LENS_FACING, &mut e) == 0 && e.count > 0 { *(e.data as *const u8) } else { 255 };
        ACameraMetadata_free(md);
        if facing == want { return Some(id.clone()); }
    }
    ids.into_iter().next()
}

#[allow(clippy::too_many_arguments)]
fn video(w: u32, h: u32, fps: i32, kbps: u32, front: bool, stop: Arc<AtomicBool>, headers: Arc<Mutex<Headers>>, push: impl Fn(Packet), started: Instant, ready: std::sync::mpsc::Sender<Result<(), String>>) {
    unsafe {
        let codec = AMediaCodec_createEncoderByType(c("video/avc").as_ptr());
        if codec.is_null() { let _ = ready.send(Err("This phone has no H.264 encoder.".into())); return; }
        let f = AMediaFormat_new();
        AMediaFormat_setString(f, c("mime").as_ptr(), c("video/avc").as_ptr());
        AMediaFormat_setInt32(f, c("width").as_ptr(), w as i32);
        AMediaFormat_setInt32(f, c("height").as_ptr(), h as i32);
        AMediaFormat_setInt32(f, c("bitrate").as_ptr(), (kbps * 1000) as i32);
        AMediaFormat_setInt32(f, c("bitrate-mode").as_ptr(), 2);   // CBR
        AMediaFormat_setInt32(f, c("frame-rate").as_ptr(), fps);
        AMediaFormat_setInt32(f, c("i-frame-interval").as_ptr(), 2);
        AMediaFormat_setInt32(f, c("color-format").as_ptr(), COLOR_FORMAT_SURFACE);
        let ok = AMediaCodec_configure(codec, f, std::ptr::null_mut(), std::ptr::null_mut(), 1);
        AMediaFormat_delete(f);
        if ok != 0 { AMediaCodec_delete(codec); let _ = ready.send(Err("The phone's video encoder didn't accept the settings.".into())); return; }
        let mut surface = std::ptr::null_mut();
        if AMediaCodec_createInputSurface(codec, &mut surface) != 0 || surface.is_null() { AMediaCodec_delete(codec); let _ = ready.send(Err("The phone's video encoder can't take camera frames (needs Android 8 or newer).".into())); return; }
        if AMediaCodec_start(codec) != 0 { ANativeWindow_release(surface); AMediaCodec_delete(codec); let _ = ready.send(Err("The phone's video encoder didn't start.".into())); return; }
        // Camera → the encoder's surface.
        let mgr = ACameraManager_create();
        let Some(id) = pick_camera(mgr, front) else { cleanup_codec(codec, surface); ACameraManager_delete(mgr); let _ = ready.send(Err("No camera found.".into())); return; };
        let mut dcb = ACameraDevice_StateCallbacks { context: std::ptr::null_mut(), onDisconnected: cam_disconnected, onError: cam_error };
        let mut dev = std::ptr::null_mut();
        if ACameraManager_openCamera(mgr, id.as_ptr(), &mut dcb, &mut dev) != 0 || dev.is_null() { cleanup_codec(codec, surface); ACameraManager_delete(mgr); let _ = ready.send(Err("Couldn't open the camera (is another app using it?).".into())); return; }
        let (mut cont, mut out, mut target, mut req, mut sess) = (std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
        let scb = ACameraCaptureSession_stateCallbacks { context: std::ptr::null_mut(), onClosed: sess_cb, onReady: sess_cb, onActive: sess_cb };
        let fine = ACaptureSessionOutputContainer_create(&mut cont) == 0
            && ACaptureSessionOutput_create(surface, &mut out) == 0
            && ACaptureSessionOutputContainer_add(cont, out) == 0
            && ACameraDevice_createCaptureRequest(dev, TEMPLATE_RECORD, &mut req) == 0
            && ACameraOutputTarget_create(surface, &mut target) == 0
            && ACaptureRequest_addTarget(req, target) == 0
            && { let r = [fps, fps]; ACaptureRequest_setEntry_i32(req, AE_TARGET_FPS_RANGE, 2, r.as_ptr()); true }
            && ACameraDevice_createCaptureSession(dev, cont, &scb, &mut sess) == 0
            && { let mut reqs = [req]; ACameraCaptureSession_setRepeatingRequest(sess, std::ptr::null_mut(), 1, reqs.as_mut_ptr(), std::ptr::null_mut()) == 0 };
        if !fine {
            if !sess.is_null() { ACameraCaptureSession_close(sess); }
            ACameraDevice_close(dev); ACameraManager_delete(mgr); cleanup_codec(codec, surface);
            let _ = ready.send(Err("The camera couldn't start recording at this size.".into()));
            return;
        }
        let _ = ready.send(Ok(()));
        // Encoded frames → FLV video packets.
        let mut info = AMediaCodecBufferInfo::default();
        let mut first_pts: Option<(i64, u32)> = None;
        let (mut frames, mut bytes, mut since) = (0u64, 0u64, Instant::now());
        while !stop.load(Ordering::Relaxed) {
            let idx = AMediaCodec_dequeueOutputBuffer(codec, &mut info, 20_000);
            if idx == INFO_TRY_AGAIN_LATER { continue; }
            if idx == INFO_OUTPUT_FORMAT_CHANGED {
                let of = AMediaCodec_getOutputFormat(codec);
                let (mut a, mut an, mut b, mut bn) = (std::ptr::null_mut(), 0usize, std::ptr::null_mut(), 0usize);
                if AMediaFormat_getBuffer(of, c("csd-0").as_ptr(), &mut a, &mut an) && AMediaFormat_getBuffer(of, c("csd-1").as_ptr(), &mut b, &mut bn) {
                    let sps_b = std::slice::from_raw_parts(a as *const u8, an).to_vec();
                    let pps_b = std::slice::from_raw_parts(b as *const u8, bn).to_vec();
                    set_avc_header(&headers, &push, &sps_b, &pps_b);
                }
                AMediaFormat_delete(of);
                continue;
            }
            if idx < 0 { continue; }
            let mut size = 0usize;
            let buf = AMediaCodec_getOutputBuffer(codec, idx as usize, &mut size);
            if !buf.is_null() && info.size > 0 {
                let data = std::slice::from_raw_parts(buf.add(info.offset.max(0) as usize), info.size as usize);
                if info.flags & FLAG_CONFIG != 0 {
                    // SPS + PPS in Annex B (some phones send them here instead of in the format).
                    let nals = rtmp::annexb_nals(data);
                    if let (Some(s), Some(p)) = (nals.iter().find(|n| n[0] & 0x1f == 7), nals.iter().find(|n| n[0] & 0x1f == 8)) { set_avc_header(&headers, &push, s, p); }
                } else {
                    let (p0, t0) = *first_pts.get_or_insert((info.presentationTimeUs, started.elapsed().as_millis() as u32));
                    let ts = t0 + ((info.presentationTimeUs - p0).max(0) / 1000) as u32;
                    let nals = rtmp::annexb_nals(data);
                    let key = info.flags & FLAG_KEY != 0 || nals.iter().any(|n| n[0] & 0x1f == 5);
                    let payload = rtmp::avc_frame(&nals, key, 0);
                    bytes += payload.len() as u64; frames += 1;
                    push(Packet { kind: 9, ts, key, data: Arc::new(payload) });
                }
            }
            AMediaCodec_releaseOutputBuffer(codec, idx as usize, false);
            if since.elapsed().as_secs() >= 1 { let kb = bytes as f64 * 8.0 / 1000.0 / since.elapsed().as_secs_f64(); *lock(frames_cell()) = (frames, kb.round()); bytes = 0; since = Instant::now(); }
            if info.flags & FLAG_EOS != 0 { break; }
        }
        ACameraCaptureSession_stopRepeating(sess);
        ACameraCaptureSession_close(sess);
        ACameraDevice_close(dev);
        ACaptureRequest_free(req); ACameraOutputTarget_free(target); ACaptureSessionOutput_free(out); ACaptureSessionOutputContainer_free(cont);
        ACameraManager_delete(mgr);
        cleanup_codec(codec, surface);
    }
}

unsafe fn cleanup_codec(codec: *mut c_void, surface: *mut c_void) {
    AMediaCodec_stop(codec);
    if !surface.is_null() { ANativeWindow_release(surface); }
    AMediaCodec_delete(codec);
}

/// SPS/PPS may arrive with or without start codes.
fn strip_start(b: &[u8]) -> &[u8] { if b.starts_with(&[0, 0, 0, 1]) { &b[4..] } else if b.starts_with(&[0, 0, 1]) { &b[3..] } else { b } }

fn set_avc_header(headers: &Arc<Mutex<Headers>>, push: &impl Fn(Packet), sps: &[u8], pps: &[u8]) {
    let hdr = Arc::new(rtmp::avc_seq_header(strip_start(sps), strip_start(pps)));
    let changed = lock(headers).video.as_ref().map(|v| **v != *hdr).unwrap_or(true);
    lock(headers).video = Some(hdr.clone());
    // Connections that are already up get the new header in the stream.
    if changed { push(Packet { kind: 9, ts: 0, key: true, data: hdr }); }
}

fn audio(kbps: u32, stop: Arc<AtomicBool>, headers: Arc<Mutex<Headers>>, push: impl Fn(Packet), started: Instant) {
    unsafe {
        // Microphone
        let mut b = std::ptr::null_mut();
        if AAudio_createStreamBuilder(&mut b) != 0 { return; }
        AAudioStreamBuilder_setDirection(b, 1);        // input
        AAudioStreamBuilder_setSampleRate(b, 48000);
        AAudioStreamBuilder_setChannelCount(b, 1);
        AAudioStreamBuilder_setFormat(b, 1);           // PCM 16-bit
        AAudioStreamBuilder_setSharingMode(b, 1);      // shared
        let mut mic = std::ptr::null_mut();
        let opened = AAudioStreamBuilder_openStream(b, &mut mic);
        AAudioStreamBuilder_delete(b);
        if opened != 0 || mic.is_null() { *lock(note_cell()) = "The microphone didn't open; streaming without sound.".into(); return; }
        let rate = AAudioStream_getSampleRate(mic).max(8000);
        let ch = AAudioStream_getChannelCount(mic).clamp(1, 2);
        // AAC encoder (stereo out; a mono mic goes to both sides).
        let codec = AMediaCodec_createEncoderByType(c("audio/mp4a-latm").as_ptr());
        if codec.is_null() { AAudioStream_close(mic); return; }
        let f = AMediaFormat_new();
        AMediaFormat_setString(f, c("mime").as_ptr(), c("audio/mp4a-latm").as_ptr());
        AMediaFormat_setInt32(f, c("sample-rate").as_ptr(), rate);
        AMediaFormat_setInt32(f, c("channel-count").as_ptr(), 2);
        AMediaFormat_setInt32(f, c("bitrate").as_ptr(), (kbps * 1000) as i32);
        AMediaFormat_setInt32(f, c("aac-profile").as_ptr(), 2);
        AMediaFormat_setInt32(f, c("max-input-size").as_ptr(), 16384);
        let ok = AMediaCodec_configure(codec, f, std::ptr::null_mut(), std::ptr::null_mut(), 1);
        AMediaFormat_delete(f);
        if ok != 0 || AMediaCodec_start(codec) != 0 { AMediaCodec_delete(codec); AAudioStream_close(mic); return; }
        lock(&headers).meta.5 = rate as u32;
        AAudioStream_requestStart(mic);
        let t0 = started.elapsed().as_millis() as u64;
        let mut pcm = vec![0i16; 1024 * ch as usize];
        let mut stereo: Vec<i16> = Vec::with_capacity(2048);
        let mut samples: u64 = 0;
        let mut info = AMediaCodecBufferInfo::default();
        while !stop.load(Ordering::Relaxed) {
            let n = AAudioStream_read(mic, pcm.as_mut_ptr() as *mut c_void, 1024, 100_000_000);
            if n < 0 { break; }
            if n > 0 {
                stereo.clear();
                for i in 0..n as usize { if ch == 1 { stereo.push(pcm[i]); stereo.push(pcm[i]); } else { stereo.push(pcm[i * 2]); stereo.push(pcm[i * 2 + 1]); } }
                let mut off = 0usize;
                while off < stereo.len() {
                    let idx = AMediaCodec_dequeueInputBuffer(codec, 10_000);
                    if idx < 0 { break; }
                    let mut cap = 0usize;
                    let ib = AMediaCodec_getInputBuffer(codec, idx as usize, &mut cap);
                    let take = ((stereo.len() - off) * 2).min(cap) / 4 * 4;
                    if ib.is_null() || take == 0 { AMediaCodec_queueInputBuffer(codec, idx as usize, 0, 0, 0, 0); break; }
                    std::ptr::copy_nonoverlapping(stereo.as_ptr().add(off) as *const u8, ib, take);
                    let pts_us = samples * 1_000_000 / rate as u64;
                    AMediaCodec_queueInputBuffer(codec, idx as usize, 0, take, pts_us, 0);
                    let frames = (take / 4) as u64;
                    samples += frames; off += take / 2;
                }
            }
            // Drain encoded AAC.
            loop {
                let idx = AMediaCodec_dequeueOutputBuffer(codec, &mut info, 0);
                if idx == INFO_TRY_AGAIN_LATER { break; }
                if idx == INFO_OUTPUT_FORMAT_CHANGED { continue; }
                if idx < 0 { break; }
                let mut size = 0usize;
                let buf = AMediaCodec_getOutputBuffer(codec, idx as usize, &mut size);
                if !buf.is_null() && info.size > 0 {
                    let data = std::slice::from_raw_parts(buf.add(info.offset.max(0) as usize), info.size as usize);
                    if info.flags & FLAG_CONFIG != 0 {
                        let hdr = Arc::new(rtmp::aac_seq_header(data));
                        lock(&headers).audio = Some(hdr.clone());
                        push(Packet { kind: 8, ts: 0, key: true, data: hdr });
                    } else {
                        if lock(&headers).audio.is_none() { let hdr = Arc::new(rtmp::aac_seq_header(&rtmp::aac_asc(rate as u32, 2))); lock(&headers).audio = Some(hdr.clone()); push(Packet { kind: 8, ts: 0, key: true, data: hdr }); }
                        let ts = (t0 + (info.presentationTimeUs.max(0) as u64) / 1000) as u32;
                        push(Packet { kind: 8, ts, key: true, data: Arc::new(rtmp::aac_frame(data)) });
                    }
                }
                AMediaCodec_releaseOutputBuffer(codec, idx as usize, false);
            }
        }
        AAudioStream_requestStop(mic);
        AAudioStream_close(mic);
        AMediaCodec_stop(codec);
        AMediaCodec_delete(codec);
    }
}
