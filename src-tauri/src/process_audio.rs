use serde::{Deserialize, Serialize};
use std::collections::HashSet;
#[cfg(any(windows, test))]
use std::collections::HashMap;
#[cfg(windows)]
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use sysinfo::{ProcessRefreshKind, RefreshKind, System};
use tokio::sync::broadcast;
#[cfg(windows)]
use wasapi::{initialize_mta, AudioClient, Direction, SampleType, StreamMode, WaveFormat};
#[cfg(windows)]
use windows::core::{w, BOOL};
#[cfg(windows)]
use windows::Win32::System::Threading::{AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW};
#[cfg(windows)]
use windows::Win32::Foundation::{HWND, LPARAM};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindow, GetWindowLongW, GetWindowTextLengthW, GetWindowThreadProcessId,
    IsWindowVisible, GWL_EXSTYLE, GW_OWNER, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
};

// Per-process capture is WASAPI-only: elsewhere the process list is empty and the
// UI falls back to the browser's system audio.
#[cfg(not(windows))]
fn get_pids_with_visible_windows() -> HashSet<u32> {
    HashSet::new()
}


/// Enumerates top-level, visible, titled windows (the same "alt-tab" heuristic Windows
/// itself uses) and returns the set of process IDs that own at least one of them. This
/// is what separates real user-facing apps/games from background services.
#[cfg(windows)]
fn get_pids_with_visible_windows() -> HashSet<u32> {
    let mut pids: HashSet<u32> = HashSet::new();
    unsafe {
        let _ = EnumWindows(
            Some(enum_windows_callback),
            LPARAM(&mut pids as *mut HashSet<u32> as isize),
        );
    }
    pids
}

#[cfg(windows)]
unsafe extern "system" fn enum_windows_callback(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let pids = &mut *(lparam.0 as *mut HashSet<u32>);

    if !IsWindowVisible(hwnd).as_bool() {
        return BOOL(1);
    }
    if GetWindowTextLengthW(hwnd) == 0 {
        return BOOL(1);
    }

    let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
    let is_app_window = (ex_style & WS_EX_APPWINDOW.0) != 0;
    let is_tool_window = (ex_style & WS_EX_TOOLWINDOW.0) != 0;
    if is_tool_window && !is_app_window {
        return BOOL(1);
    }

    // Skip windows owned by another window (tooltips, dialogs) unless explicitly an app window.
    let has_owner = GetWindow(hwnd, GW_OWNER).map(|owner| owner.0 != std::ptr::null_mut()).unwrap_or(false);
    if has_owner && !is_app_window {
        return BOOL(1);
    }

    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid != 0 {
        pids.insert(pid);
    }

    BOOL(1)
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct AppProcess {
    pub pid: u32,
    pub name: String,
    pub display_name: String,
}

/// Lists all user-facing desktop applications and games running on the system
pub fn get_running_app_processes() -> Vec<AppProcess> {
    let mut sys = System::new_with_specifics(
        RefreshKind::new().with_processes(ProcessRefreshKind::new()),
    );
    sys.refresh_processes();

    // List of common Windows background system binaries to ignore
    let ignored_system_binaries: HashSet<&str> = [
        "svchost.exe", "csrss.exe", "wininit.exe", "services.exe", "lsass.exe",
        "smss.exe", "winlogon.exe", "fontdrvhost.exe", "dwm.exe", "explorer.exe",
        "conhost.exe", "sihost.exe", "taskhostw.exe", "SearchIndexer.exe",
        "SearchApp.exe", "StartMenuExperienceHost.exe", "RuntimeBroker.exe",
        "ShellExperienceHost.exe", "ctfmon.exe", "SystemIdleProcess", "System",
        "Registry", "Memory Compression", "spoolsv.exe", "audiodg.exe",
        "harmony.exe", "cloudflared.exe"
    ].iter().cloned().collect();

    let visible_pids = get_pids_with_visible_windows();

    let mut seen_names = HashSet::new();
    let mut processes = Vec::new();

    for (pid, process) in sys.processes() {
        // Only list processes that own at least one visible, titled window (the same
        // heuristic the Windows taskbar/Alt+Tab use) — filters out background services.
        if !visible_pids.contains(&pid.as_u32()) {
            continue;
        }

        let name = process.name().to_string();
        let name_lower = name.to_lowercase();

        // Skip ignored background processes
        if ignored_system_binaries.contains(name.as_str()) || name.starts_with("svchost") {
            continue;
        }

        // Avoid adding duplicate named processes (e.g. Chrome tabs)
        if !seen_names.insert(name_lower.clone()) {
            continue;
        }

        // Format clean display name
        let display_name = name
            .trim_end_matches(".exe")
            .trim_end_matches(".EXE")
            .to_string();

        processes.push(AppProcess {
            pid: pid.as_u32(),
            name: name.clone(),
            display_name,
        });
    }

    // Sort alphabetically by display name
    processes.sort_by(|a, b| a.display_name.to_lowercase().cmp(&b.display_name.to_lowercase()));

    processes
}

#[cfg(any(windows, test))]
const DISCORD_BINARIES: [&str; 3] = ["discord.exe", "discordptb.exe", "discordcanary.exe"];

/// UI key for "every Discord client": expands to Stable, PTB and Canary.
#[cfg(any(windows, test))]
const DISCORD_KEY: &str = "discord.exe";

/// (pid, exe name, parent pid) for every running process.
#[cfg(any(windows, test))]
type ProcSnapshot = Vec<(u32, String, Option<u32>)>;

/// Lowercases the excluded executable names and expands the Discord key.
#[cfg(any(windows, test))]
fn normalize_excluded(names: &[String]) -> HashSet<String> {
    let mut set: HashSet<String> = names
        .iter()
        .map(|n| n.trim().to_lowercase())
        .filter(|n| !n.is_empty())
        .collect();
    if set.contains(DISCORD_KEY) {
        set.extend(DISCORD_BINARIES.iter().map(|s| s.to_string()));
    }
    set
}

/// Roots of the excluded process trees: matching processes whose parent doesn't match
/// too. Excluding a root's tree removes every helper process (for Discord, including
/// the one that renders voice-call audio).
#[cfg(any(windows, test))]
fn excluded_root_pids(procs: &[(u32, String, Option<u32>)], names: &HashSet<String>) -> Vec<u32> {
    let matching: HashSet<u32> = procs
        .iter()
        .filter(|(_, name, _)| names.contains(&name.to_lowercase()))
        .map(|(pid, _, _)| *pid)
        .collect();
    procs
        .iter()
        .filter(|(pid, _, parent)| {
            matching.contains(pid) && !parent.is_some_and(|p| matching.contains(&p))
        })
        .map(|(pid, _, _)| *pid)
        .collect()
}

/// True when `pid` is one of `roots` or descends from one of them.
#[cfg(any(windows, test))]
fn in_trees(pid: u32, roots: &HashSet<u32>, parents: &HashMap<u32, u32>) -> bool {
    let mut cur = pid;
    // Bounded walk: PID reuse can create parent cycles.
    for _ in 0..64 {
        if roots.contains(&cur) {
            return true;
        }
        match parents.get(&cur) {
            Some(&p) if p != cur => cur = p,
            _ => return false,
        }
    }
    false
}

/// Picks which audio-session processes to capture (INCLUDE mode) so the mix equals
/// "everything except the excluded trees": drops PID 0 (system sounds can't be
/// captured per process), the excluded trees and Harmony's own tree, and any PID whose
/// ancestor is already picked (its tree is included; capturing it twice doubles it).
#[cfg(any(windows, test))]
fn plan_include_pids(
    session_pids: &[u32],
    excluded_roots: &[u32],
    self_pid: u32,
    procs: &[(u32, String, Option<u32>)],
) -> Vec<u32> {
    let parents: HashMap<u32, u32> = procs
        .iter()
        .filter_map(|(pid, _, parent)| parent.map(|p| (*pid, p)))
        .collect();
    let mut blocked: HashSet<u32> = excluded_roots.iter().copied().collect();
    blocked.insert(self_pid);

    let candidates: HashSet<u32> = session_pids
        .iter()
        .copied()
        .filter(|&pid| pid != 0 && !in_trees(pid, &blocked, &parents))
        .collect();

    let mut picked: Vec<u32> = candidates
        .iter()
        .copied()
        .filter(|&pid| {
            let ancestor = parents.get(&pid).copied().filter(|&p| p != pid);
            !ancestor.is_some_and(|a| in_trees(a, &candidates, &parents))
        })
        .collect();
    picked.sort_unstable();
    picked
}

#[cfg(windows)]
fn process_snapshot() -> ProcSnapshot {
    let mut sys = System::new_with_specifics(
        RefreshKind::new().with_processes(ProcessRefreshKind::new()),
    );
    sys.refresh_processes();
    sys.processes()
        .iter()
        .map(|(pid, p)| (pid.as_u32(), p.name().to_string(), p.parent().map(|pp| pp.as_u32())))
        .collect()
}

/// PIDs owning an audio session on the default playback device (what the Windows
/// volume mixer lists). Needs COM initialized on the calling thread.
#[cfg(windows)]
fn audio_session_pids() -> Vec<u32> {
    use windows::core::Interface;
    use windows::Win32::Media::Audio::{
        eConsole, eRender, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator,
        MMDeviceEnumerator,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

    let mut pids = Vec::new();
    unsafe {
        let Ok(enumerator) =
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return pids;
        };
        let Ok(device) = enumerator.GetDefaultAudioEndpoint(eRender, eConsole) else {
            return pids;
        };
        let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
            return pids;
        };
        let Ok(sessions) = manager.GetSessionEnumerator() else {
            return pids;
        };
        for i in 0..sessions.GetCount().unwrap_or(0) {
            let pid = sessions
                .GetSession(i)
                .and_then(|s| s.cast::<IAudioSessionControl2>())
                .and_then(|s2| s2.GetProcessId());
            if let Ok(pid) = pid {
                pids.push(pid);
            }
        }
    }
    pids
}

/// Audio Broadcaster that feeds real-time PCM audio chunks (48kHz, stereo, float32)
/// captured via the Windows Process Loopback API (WASAPI) for a specific target process.
#[derive(Clone)]
pub struct AudioLoopbackManager {
    pub sender: broadcast::Sender<Vec<u8>>,
    is_running: Arc<AtomicBool>,
    thread_handle: Arc<Mutex<Option<JoinHandle<()>>>>,
}

impl Default for AudioLoopbackManager {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioLoopbackManager {
    pub fn new() -> Self {
        let (sender, _) = broadcast::channel(64);
        Self {
            sender,
            is_running: Arc::new(AtomicBool::new(false)),
            thread_handle: Arc::new(Mutex::new(None)),
        }
    }

    /// With `Some(pid)`, captures only that process tree (INCLUDE mode). With `None`,
    /// captures the whole system mix minus the `excluded` executables (Discord by
    /// default, so call voices never reach the stream). One excluded tree uses the
    /// native EXCLUDE mode; several are mixed from per-app captures, because the API
    /// excludes a single tree. With nothing to exclude, Harmony's own tree is excluded
    /// to avoid self-echo.
    /// Returns an error if Process Loopback Capture isn't available (pre Windows 10 2004),
    /// and `Ok(Some(warning))` when a chosen source wasn't running.
    pub fn start_capture(
        &self,
        target_pid: Option<u32>,
        excluded: Vec<String>,
    ) -> Result<Option<String>, String> {
        self.stop_capture();

        #[cfg(not(windows))]
        {
            let _ = (target_pid, excluded);
            return Err("Captura de áudio por processo requer Windows 10 2004+ ou Windows 11.".to_string());
        }

        #[cfg(windows)]
        {
            if let Some(pid) = target_pid {
                return self.spawn_capture(pid, true).map(|_| None);
            }

            let names = normalize_excluded(&excluded);
            let procs = process_snapshot();
            let roots = excluded_root_pids(&procs, &names);

            let running: HashSet<String> = procs.iter().map(|(_, n, _)| n.to_lowercase()).collect();
            let mut missing: Vec<String> = excluded
                .iter()
                .map(|n| n.trim().to_lowercase())
                .filter(|n| !n.is_empty())
                .filter(|n| {
                    if n == DISCORD_KEY {
                        !DISCORD_BINARIES.iter().any(|d| running.contains(*d))
                    } else {
                        !running.contains(n)
                    }
                })
                .map(|n| {
                    if n == DISCORD_KEY {
                        "Discord".to_string()
                    } else {
                        n.trim_end_matches(".exe").to_string()
                    }
                })
                .collect();
            missing.sort();
            missing.dedup();

            let mixed = roots.len() > 1;
            let result = match roots.as_slice() {
                [] => self.spawn_capture(std::process::id(), false),
                [root] => self.spawn_capture(*root, false),
                _ => self.spawn_mixed_capture(names),
            };

            // Native EXCLUDE is fixed at start, so a source opened later leaks; the mixed
            // mode rescans every few seconds and keeps late-started sources out.
            let warning = if missing.is_empty() || mixed {
                None
            } else {
                Some(format!(
                    "Não estava aberto ao iniciar: {}. Se abrir agora, o som vai vazar na live: reinicie a transmissão depois de abrir.",
                    missing.join(", ")
                ))
            };
            result.map(|_| warning)
        }
    }

    #[cfg(windows)]
    fn spawn_mixed_capture(&self, excluded_names: HashSet<String>) -> Result<(), String> {
        let is_running = Arc::clone(&self.is_running);
        is_running.store(true, Ordering::SeqCst);

        let sender = self.sender.clone();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();

        let handle = std::thread::Builder::new()
            .name("harmony-audio-mixer".to_string())
            .spawn(move || run_mix_loop(excluded_names, is_running, sender, ready_tx))
            .map_err(|e| format!("Falha ao iniciar thread de mixagem de áudio: {}", e))?;

        *self.thread_handle.lock().unwrap() = Some(handle);

        match ready_rx.recv_timeout(std::time::Duration::from_secs(5)) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => {
                self.stop_capture();
                Err(e)
            }
            Err(_) => {
                self.stop_capture();
                Err("Tempo esgotado ao iniciar a captura de áudio".to_string())
            }
        }
    }

    #[cfg(windows)]
    fn spawn_capture(&self, target_pid: u32, include: bool) -> Result<(), String> {
        let is_running = Arc::clone(&self.is_running);
        is_running.store(true, Ordering::SeqCst);

        let sender = self.sender.clone();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();

        let handle = std::thread::Builder::new()
            .name("harmony-audio-capture".to_string())
            .spawn(move || {
                run_capture_loop(target_pid, include, is_running, move |chunk| {
                    let _ = sender.send(chunk);
                }, ready_tx);
            })
            .map_err(|e| format!("Falha ao iniciar thread de captura de áudio: {}", e))?;

        {
            let mut guard = self.thread_handle.lock().unwrap();
            *guard = Some(handle);
        }

        match ready_rx.recv_timeout(std::time::Duration::from_secs(3)) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => {
                self.stop_capture();
                Err(e)
            }
            Err(_) => {
                self.stop_capture();
                Err("Tempo esgotado ao iniciar a captura de áudio do processo".to_string())
            }
        }
    }

    pub fn stop_capture(&self) {
        self.is_running.store(false, Ordering::SeqCst);

        let handle = {
            let mut guard = self.thread_handle.lock().unwrap();
            guard.take()
        };

        if let Some(handle) = handle {
            let _ = handle.join();
        }
    }
}

/// Runs entirely on a dedicated OS thread: WASAPI's Process Loopback API relies on COM
/// objects created and driven from a single apartment-threaded context.
#[cfg(windows)]
fn run_capture_loop(
    target_pid: u32,
    include: bool,
    is_running: Arc<AtomicBool>,
    mut sink: impl FnMut(Vec<u8>),
    ready_tx: std::sync::mpsc::Sender<Result<(), String>>,
) {
    if let Err(e) = initialize_mta().ok() {
        let _ = ready_tx.send(Err(format!(
            "Falha ao inicializar COM (MTA): {:?}. Verifique se o Windows é compatível.",
            e
        )));
        return;
    }

    let desired_format = WaveFormat::new(32, 32, &SampleType::Float, 48000, 2, None);
    let block_align = desired_format.get_blockalign() as usize;

    // Games peg the CPU; MMCSS "Pro Audio" keeps this thread from being starved.
    // Best effort: without it capture still works, just at normal priority.
    let mmcss = unsafe {
        let mut task_index = 0u32;
        AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task_index).ok()
    };

    let mut audio_client =
        match AudioClient::new_application_loopback_client(target_pid, include) {
            Ok(client) => client,
            Err(e) => {
                let _ = ready_tx.send(Err(format!(
                    "Captura de áudio por processo indisponível: {}. Requer Windows 10 2004+ ou Windows 11.",
                    e
                )));
                return;
            }
        };

    let mode = StreamMode::EventsShared {
        autoconvert: true,
        buffer_duration_hns: 200_000,
    };

    if let Err(e) = audio_client.initialize_client(&desired_format, &Direction::Capture, &mode) {
        let _ = ready_tx.send(Err(format!(
            "Falha ao inicializar cliente de áudio para o processo {}: {}",
            target_pid, e
        )));
        return;
    }

    let h_event = match audio_client.set_get_eventhandle() {
        Ok(ev) => ev,
        Err(e) => {
            let _ = ready_tx.send(Err(format!("Falha ao criar evento de captura: {}", e)));
            return;
        }
    };

    let capture_client = match audio_client.get_audiocaptureclient() {
        Ok(c) => c,
        Err(e) => {
            let _ = ready_tx.send(Err(format!(
                "Falha ao obter cliente de captura de áudio: {}",
                e
            )));
            return;
        }
    };

    if let Err(e) = audio_client.start_stream() {
        let _ = ready_tx.send(Err(format!("Falha ao iniciar fluxo de áudio: {}", e)));
        return;
    }

    let _ = ready_tx.send(Ok(()));

    // 20ms frames (960 samples per channel) to match the WebRTC audio pipeline cadence.
    const FRAMES_PER_CHUNK: usize = 960;
    let chunk_byte_size = block_align * FRAMES_PER_CHUNK;
    let mut sample_queue: VecDeque<u8> = VecDeque::with_capacity(chunk_byte_size * 4);

    'capture: while is_running.load(Ordering::Relaxed) {
        // One event can cover several packets; drain them all or the backlog overruns.
        loop {
            match capture_client.get_next_packet_size() {
                Ok(Some(frames)) if frames > 0 => {
                    let start = sample_queue.len();
                    match capture_client.read_from_device_to_deque(&mut sample_queue) {
                        // SILENT means the bytes are garbage and must be treated as zeros.
                        Ok(info) if info.flags.silent => {
                            sample_queue.range_mut(start..).for_each(|b| *b = 0);
                        }
                        Ok(_) => {}
                        Err(_) => break 'capture,
                    }
                }
                Ok(_) => break,
                Err(_) => break 'capture,
            }
        }

        while sample_queue.len() >= chunk_byte_size {
            let chunk: Vec<u8> = sample_queue.drain(..chunk_byte_size).collect();
            sink(chunk);
        }

        if h_event.wait_for_event(200).is_err() {
            // Timeout is expected while idle; keep polling as long as we're told to run.
            continue;
        }
    }

    let _ = audio_client.stop_stream();
    if let Some(handle) = mmcss {
        let _ = unsafe { AvRevertMmThreadCharacteristics(handle) };
    }
}

/// 20ms of 48kHz stereo float32: the chunk size every capture path sends.
#[cfg(any(windows, test))]
const MIX_CHUNK_BYTES: usize = 960 * 2 * 4;

/// Adds one float32 LE chunk into the mix accumulator.
#[cfg(any(windows, test))]
fn add_chunk(mix: &mut [f32], chunk: &[u8]) {
    for (acc, b) in mix.iter_mut().zip(chunk.chunks_exact(4)) {
        *acc += f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    }
}

#[cfg(any(windows, test))]
fn encode_mix(mix: &[f32]) -> Vec<u8> {
    mix.iter().flat_map(|v| v.clamp(-1.0, 1.0).to_le_bytes()).collect()
}

/// One per-app INCLUDE capture feeding the mixer.
#[cfg(windows)]
struct MixSource {
    pid: u32,
    queue: Arc<Mutex<VecDeque<u8>>>,
    running: Arc<AtomicBool>,
    handle: JoinHandle<()>,
    primed: bool,
}

#[cfg(windows)]
fn spawn_mix_source(pid: u32) -> Option<MixSource> {
    let queue = Arc::new(Mutex::new(VecDeque::new()));
    let running = Arc::new(AtomicBool::new(true));
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();

    let q = Arc::clone(&queue);
    let r = Arc::clone(&running);
    let handle = std::thread::Builder::new()
        .name(format!("harmony-audio-src-{}", pid))
        .spawn(move || {
            run_capture_loop(pid, true, r, move |chunk| {
                q.lock().unwrap().extend(chunk);
            }, ready_tx)
        })
        .ok()?;

    match ready_rx.recv_timeout(std::time::Duration::from_secs(2)) {
        Ok(Ok(())) => Some(MixSource { pid, queue, running, handle, primed: false }),
        _ => {
            // Failed or stuck in init: tell it to stop and let it finish on its own.
            running.store(false, Ordering::SeqCst);
            None
        }
    }
}

/// Keeps one INCLUDE capture per app that plays audio, minus the excluded trees and
/// Harmony itself. Rescans so apps opened (or excluded apps restarted) mid-stream are
/// handled.
#[cfg(windows)]
fn rescan_mix_sources(sources: &Mutex<Vec<MixSource>>, excluded_names: &HashSet<String>) {
    let procs = process_snapshot();
    let roots = excluded_root_pids(&procs, excluded_names);
    let wanted = plan_include_pids(&audio_session_pids(), &roots, std::process::id(), &procs);

    let mut stale = Vec::new();
    {
        let mut guard = sources.lock().unwrap();
        // Drop sources whose process exited (thread ended) or that are now excluded.
        let mut i = 0;
        while i < guard.len() {
            if guard[i].handle.is_finished() || !wanted.contains(&guard[i].pid) {
                stale.push(guard.swap_remove(i));
            } else {
                i += 1;
            }
        }
    }
    for s in stale {
        s.running.store(false, Ordering::SeqCst);
        let _ = s.handle.join();
    }

    let current: HashSet<u32> = sources.lock().unwrap().iter().map(|s| s.pid).collect();
    for pid in wanted.into_iter().filter(|p| !current.contains(p)) {
        if let Some(src) = spawn_mix_source(pid) {
            sources.lock().unwrap().push(src);
        }
    }
}

/// Mixes the per-app captures on a 20ms wall-clock tick. A source joins the mix after
/// 40ms of buffer and falls back to silence on underrun (apps send nothing while
/// quiet), so one stalled app never blocks the others.
#[cfg(windows)]
fn run_mix_loop(
    excluded_names: HashSet<String>,
    is_running: Arc<AtomicBool>,
    sender: broadcast::Sender<Vec<u8>>,
    ready_tx: std::sync::mpsc::Sender<Result<(), String>>,
) {
    use std::time::{Duration, Instant};

    if let Err(e) = initialize_mta().ok() {
        let _ = ready_tx.send(Err(format!("Falha ao inicializar COM (MTA): {:?}", e)));
        return;
    }

    let sources: Arc<Mutex<Vec<MixSource>>> = Arc::new(Mutex::new(Vec::new()));
    rescan_mix_sources(&sources, &excluded_names);
    let _ = ready_tx.send(Ok(()));

    // Rescanning spawns captures (COM init, a process snapshot): keep it off the tick.
    let scanner = {
        let sources = Arc::clone(&sources);
        let is_running = Arc::clone(&is_running);
        std::thread::Builder::new()
            .name("harmony-audio-scan".to_string())
            .spawn(move || {
                if initialize_mta().ok().is_err() {
                    return;
                }
                let mut last = Instant::now();
                while is_running.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(200));
                    if last.elapsed() >= Duration::from_secs(2) {
                        rescan_mix_sources(&sources, &excluded_names);
                        last = Instant::now();
                    }
                }
            })
            .ok()
    };

    let tick = Duration::from_millis(20);
    let mut next = Instant::now() + tick;
    let mut mix = vec![0f32; MIX_CHUNK_BYTES / 4];
    let mut chunk = vec![0u8; MIX_CHUNK_BYTES];

    while is_running.load(Ordering::Relaxed) {
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        }
        next += tick;
        // Way behind (system stall): resync instead of bursting chunks.
        if Instant::now() > next + tick * 5 {
            next = Instant::now() + tick;
        }

        mix.iter_mut().for_each(|v| *v = 0.0);
        for src in sources.lock().unwrap().iter_mut() {
            let mut q = src.queue.lock().unwrap();
            // Capture clock drifting ahead of ours: drop the backlog to bound latency.
            if q.len() > MIX_CHUNK_BYTES * 10 {
                let excess = q.len() - MIX_CHUNK_BYTES * 2;
                q.drain(..excess);
            }
            if !src.primed && q.len() >= MIX_CHUNK_BYTES * 2 {
                src.primed = true;
            }
            if !src.primed {
                continue;
            }
            if q.len() < MIX_CHUNK_BYTES {
                src.primed = false;
                continue;
            }
            for (dst, b) in chunk.iter_mut().zip(q.drain(..MIX_CHUNK_BYTES)) {
                *dst = b;
            }
            add_chunk(&mut mix, &chunk);
        }
        let _ = sender.send(encode_mix(&mix));
    }

    if let Some(scanner) = scanner {
        let _ = scanner.join();
    }
    for src in sources.lock().unwrap().drain(..) {
        src.running.store(false, Ordering::SeqCst);
        let _ = src.handle.join();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> HashSet<String> {
        normalize_excluded(&list.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn picks_excluded_roots_and_ignores_children() {
        let procs = vec![
            (1, "explorer.exe".to_string(), None),
            (10, "Discord.exe".to_string(), Some(1)),
            (11, "Discord.exe".to_string(), Some(10)),
            (12, "Discord.exe".to_string(), Some(11)),
            (20, "game.exe".to_string(), Some(1)),
        ];
        let discord = names(&["discord.exe"]);
        assert_eq!(excluded_root_pids(&procs, &discord), vec![10]);
        assert!(excluded_root_pids(&procs[4..], &discord).is_empty());

        let mut two = procs.clone();
        two.push((30, "DiscordCanary.exe".to_string(), Some(1)));
        let mut roots = excluded_root_pids(&two, &discord);
        roots.sort();
        assert_eq!(roots, vec![10, 30]);

        let mut roots = excluded_root_pids(&procs, &names(&["Discord.exe", "GAME.exe"]));
        roots.sort();
        assert_eq!(roots, vec![10, 20]);
    }

    #[test]
    fn plans_captures_without_excluded_self_or_duplicates() {
        let procs = vec![
            (1, "explorer.exe".to_string(), None),
            (10, "Discord.exe".to_string(), Some(1)),
            (11, "Discord.exe".to_string(), Some(10)),
            (20, "chrome.exe".to_string(), Some(1)),
            (21, "chrome.exe".to_string(), Some(20)),
            (22, "chrome.exe".to_string(), Some(20)),
            (30, "spotify.exe".to_string(), Some(1)),
            (40, "harmony.exe".to_string(), Some(1)),
            (41, "msedgewebview2.exe".to_string(), Some(40)),
            (50, "game.exe".to_string(), Some(1)),
        ];
        let sessions = [0, 11, 21, 22, 30, 41, 50, 20];
        // Chrome's parent (20) and children (21, 22) collapse into one capture of 20.
        assert_eq!(plan_include_pids(&sessions, &[10, 30], 40, &procs), vec![20, 50]);
        assert_eq!(plan_include_pids(&[21, 22], &[10], 40, &procs), vec![21, 22]);
    }

    #[test]
    fn mixes_and_clamps() {
        let a: Vec<u8> = [0.5f32, -0.25].iter().flat_map(|v| v.to_le_bytes()).collect();
        let b: Vec<u8> = [0.75f32, -0.25].iter().flat_map(|v| v.to_le_bytes()).collect();
        let mut mix = vec![0f32; 2];
        add_chunk(&mut mix, &a);
        add_chunk(&mut mix, &b);
        let out = encode_mix(&mix);
        assert_eq!(f32::from_le_bytes(out[0..4].try_into().unwrap()), 1.0);
        assert_eq!(f32::from_le_bytes(out[4..8].try_into().unwrap()), -0.5);
    }
}
