// SPDX-License-Identifier: GPL-2.0-only
//! The Windows half: the AF_HYPERV connection to beringia-audiod and the WASAPI stream, on threads of
//! beringia-windows.exe. It connects, and connects again, until the run ends: after a connection it gives up once none
//! has been possible for 10 s (the run is over), before the first one after 60 s.
use super::jitter::Jitter;
use super::wire::{parse_hello, Decoder, HELLO_LEN};
use crate::hvsock;
use crate::live_config::AudioControl;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use windows::core::GUID;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    eCapture, eConsole, eRender, IAudioCaptureClient, IAudioClient, IAudioRenderClient, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, DEVICE_STATE_ACTIVE, WAVEFORMATEX,
    WAVEFORMATEXTENSIBLE, WAVEFORMATEXTENSIBLE_0,
};
use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows::Win32::Networking::WinSock::{closesocket, recv, send, SEND_RECV_FLAGS, SOCKET};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

/// What the player is given: beringia-audiod's port and how much to buffer.
#[derive(Clone)]
pub struct Options {
    pub vm: GUID,
    pub port: u32,
    pub target_ms: u32,
    pub max_ms: u32,
    pub idle_exit: u64,
    /// the output device by the name Windows shows (beringia config's sound.output); None or not found: the default
    pub device: Option<String>,
    /// optional live audio controller allowing hot-swapping output devices without reconnecting audiod
    pub control: Option<AudioControl>,
}

/// The active output devices and their names, as Windows shows them.
unsafe fn outputs(en: &IMMDeviceEnumerator) -> windows::core::Result<Vec<(String, IMMDevice)>> {
    let all = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
    let mut out = Vec::new();
    for i in 0..all.GetCount()? {
        let d = all.Item(i)?;
        let name = d
            .OpenPropertyStore(STGM_READ)
            .and_then(|s| s.GetValue(&PKEY_Device_FriendlyName))
            .map(|v| v.to_string())
            .unwrap_or_default();
        out.push((name, d));
    }
    Ok(out)
}

/// The names of the active output devices (the configuration page's list).
pub fn output_devices() -> Vec<String> {
    // SAFETY: COM on this thread (already set up in another mode is fine for these calls); the enumerator's own calls
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let Ok(en) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else {
            return Vec::new();
        };
        outputs(&en)
            .map(|v| v.into_iter().map(|(n, _)| n).collect())
            .unwrap_or_default()
    }
}

/// The active input (capture) devices and their names, as Windows shows them.
unsafe fn inputs(en: &IMMDeviceEnumerator) -> windows::core::Result<Vec<(String, IMMDevice)>> {
    let all = en.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
    let mut out = Vec::new();
    for i in 0..all.GetCount()? {
        let d = all.Item(i)?;
        let name = d
            .OpenPropertyStore(STGM_READ)
            .and_then(|s| s.GetValue(&PKEY_Device_FriendlyName))
            .map(|v| v.to_string())
            .unwrap_or_default();
        out.push((name, d));
    }
    Ok(out)
}

/// The names of the active input devices (the configuration page's list).
pub fn input_devices() -> Vec<String> {
    // SAFETY: COM on this thread
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let Ok(en) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else {
            return Vec::new();
        };
        inputs(&en)
            .map(|v| v.into_iter().map(|(n, _)| n).collect())
            .unwrap_or_default()
    }
}

fn say(msg: &str) {
    eprintln!("beringia-windows: sound: {msg}");
}

fn connect_audiod(o: &Options) -> Option<SOCKET> {
    // no receive timeout: macOS is silent for as long as it likes, and the run's end closes the connection
    // (beringia-audiod exits) or resets it (the VM stopped)
    hvsock::connect_port(o.vm, o.port, 2000)
}

fn recv_some(s: SOCKET, buf: &mut [u8]) -> usize {
    let n = unsafe { recv(s, buf, SEND_RECV_FLAGS(0)) };
    if n > 0 {
        n as usize
    } else {
        0
    }
}

/// Connects again and again; feeds the jitter buffer. Returns when the run is over.
fn network(o: &Options, jitter: &Mutex<Option<Jitter>>, quit: &AtomicBool) {
    let start = Instant::now();
    let mut last = None::<Instant>;
    while !quit.load(Ordering::Relaxed) {
        let give_up = match last {
            Some(t) => t.elapsed() > Duration::from_secs(o.idle_exit),
            None => start.elapsed() > Duration::from_secs(60),
        };
        if give_up {
            say("beringia-audiod is gone: the run is over");
            return;
        }
        let Some(s) = connect_audiod(o) else {
            thread::sleep(Duration::from_millis(500));
            continue;
        };
        let mut hello = [0u8; HELLO_LEN];
        let mut got = 0;
        while got < HELLO_LEN {
            let n = recv_some(s, &mut hello[got..]);
            if n == 0 {
                break;
            }
            got += n;
        }
        let h = match (got == HELLO_LEN).then(|| parse_hello(&hello)) {
            Some(Ok(h)) => h,
            Some(Err(e)) => {
                say(&e);
                unsafe {
                    let _ = closesocket(s);
                }
                return;
            }
            None => {
                unsafe {
                    let _ = closesocket(s);
                }
                last = Some(Instant::now());
                continue;
            }
        };
        say(&format!("connected: {} channels at {} Hz", h.channels, h.rate));
        *jitter.lock().unwrap() = Some(Jitter::new(h.channels, h.rate, o.target_ms, o.max_ms));
        let mut dec = Decoder::new(h.channels);
        let mut buf = vec![0u8; 64 * 1024];
        let mut samples = Vec::new();
        loop {
            let n = recv_some(s, &mut buf);
            if n == 0 {
                break;
            }
            samples.clear();
            dec.feed(&buf[..n], &mut samples);
            if let Some(j) = jitter.lock().unwrap().as_mut() {
                j.push(&samples);
            }
        }
        unsafe {
            let _ = closesocket(s);
        }
        if let Some(j) = jitter.lock().unwrap().as_mut() {
            j.reset();
        }
        say("disconnected");
        last = Some(Instant::now());
    }
}

/// Plays what the jitter buffer holds on the chosen output device (the default when none is chosen or it is not there)
/// until `done`; Err when the device went away.
fn play(
    jitter: &Mutex<Option<Jitter>>,
    done: &Mutex<bool>,
    rate: u32,
    channels: u16,
    device: Option<&str>,
    control: Option<&AudioControl>,
    dev_gen: u64,
) -> windows::core::Result<()> {
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let chosen = device.and_then(|n| outputs(&en).ok()?.into_iter().find(|(x, _)| x == n).map(|(_, d)| d));
        let dev = match chosen {
            Some(d) => d,
            None => en.GetDefaultAudioEndpoint(eRender, eConsole)?,
        };
        let client: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
        let block = 4 * channels;
        let wfx = WAVEFORMATEXTENSIBLE {
            Format: WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
                nChannels: channels,
                nSamplesPerSec: rate,
                nAvgBytesPerSec: rate * block as u32,
                nBlockAlign: block,
                wBitsPerSample: 32,
                cbSize: 22,
            },
            Samples: WAVEFORMATEXTENSIBLE_0 {
                wValidBitsPerSample: 32,
            },
            dwChannelMask: if channels == 2 { 3 } else { 0 },
            SubFormat: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
        };
        // 20 ms of device buffer; Windows converts the rate and format to the device's mix format if they differ
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            200_000,
            0,
            &wfx as *const WAVEFORMATEXTENSIBLE as *const WAVEFORMATEX,
            None,
        )?;
        let event = CreateEventW(None, false, false, None)?;
        client.SetEventHandle(event)?;
        let size = client.GetBufferSize()?;
        let render: IAudioRenderClient = client.GetService()?;
        client.Start()?;
        let mut report = Instant::now();
        let result = loop {
            if *done.lock().unwrap() {
                break Ok(());
            }
            if control.is_some_and(|c| c.output_generation() != dev_gen) {
                say("output device changed live; reopening WASAPI endpoint");
                break Ok(());
            }
            if WaitForSingleObject(event, 200) != WAIT_OBJECT_0 {
                continue;
            }
            let padding = match client.GetCurrentPadding() {
                Ok(p) => p,
                Err(e) => break Err(e),
            };
            let n = size - padding;
            if n == 0 {
                continue;
            }
            let p = match render.GetBuffer(n) {
                Ok(p) => p,
                Err(e) => break Err(e),
            };
            let out = std::slice::from_raw_parts_mut(p as *mut f32, n as usize * channels as usize);
            match jitter.lock().unwrap().as_mut() {
                Some(j) => j.pull(out),
                None => out.fill(0.0),
            }
            if let Err(e) = render.ReleaseBuffer(n, 0) {
                break Err(e);
            }
            if report.elapsed() >= Duration::from_secs(10) {
                if let Some(j) = jitter.lock().unwrap().as_ref() {
                    let ms = |f: u64| f * 1000 / rate as u64;
                    say(&format!(
                        "received {} ms, buffered {} ms, {} underruns, dropped {} ms",
                        ms(j.received_frames),
                        ms(j.frames() as u64),
                        j.underruns,
                        ms(j.dropped_frames)
                    ));
                }
                report = Instant::now();
            }
        };
        let _ = client.Stop();
        let _ = CloseHandle(event);
        result
    }
}

/// Plays until the run is over or `quit` is set: a thread for the network, this one for the device.
pub fn run(o: Options, quit: Arc<AtomicBool>) {
    // SAFETY: COM on this thread
    if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
        say("CoInitializeEx failed: no sound");
        return;
    }
    let jitter = Arc::new(Mutex::new(None::<Jitter>));
    let done = Arc::new(Mutex::new(false));
    let device = o.device.clone();
    let control = o.control.clone();
    let net = {
        let (jitter, done, quit) = (jitter.clone(), done.clone(), quit.clone());
        thread::spawn(move || {
            network(&o, &jitter, &quit);
            *done.lock().unwrap() = true;
        })
    };
    // the stream's format is beringia-audiod's (native/include/beringia/abi.h): 48 000 Hz, two channels
    while !*done.lock().unwrap() && !quit.load(Ordering::Relaxed) {
        let (cur_dev, cur_gen) = match control.as_ref() {
            Some(c) => c.output_snapshot(),
            None => (device.clone(), 0),
        };
        if let Err(e) = play(&jitter, &done, 48000, 2, cur_dev.as_deref(), control.as_ref(), cur_gen) {
            say(&format!("the output device: {e}; trying again in 1 s"));
            thread::sleep(Duration::from_secs(1));
        }
    }
    *done.lock().unwrap() = true;
    let _ = net.join();
}

/// What the microphone capture thread is given: beringia-audiod's mic port and the chosen Windows input device.
#[derive(Clone)]
pub struct MicOptions {
    pub vm: GUID,
    pub port: u32,
    pub idle_exit: u64,
    /// the input device by the name Windows shows (beringia config's sound.input); None or not found: the default
    pub device: Option<String>,
    /// optional live audio controller allowing hot-swapping input device and mic_on_demand policy
    pub control: Option<AudioControl>,
}

fn send_all(s: SOCKET, mut buf: &[u8]) -> bool {
    while !buf.is_empty() {
        let n = unsafe { send(s, buf, SEND_RECV_FLAGS(0)) };
        if n <= 0 {
            return false;
        }
        buf = &buf[n as usize..];
    }
    true
}

struct MicGate {
    active: bool,
    closed: bool,
}

/// Captures 48 kHz 2ch f32le PCM from the chosen input device while `gate.active` is true, sending whole frames to `s`.
/// Opening and closing the WASAPI `IAudioClient` strictly on `gate.active` ensures the Windows mic indicator turns off
/// whenever macOS is not recording.
fn capture_while_active(
    s: SOCKET,
    gate: &(Mutex<MicGate>, Condvar),
    quit: &AtomicBool,
    device: Option<&str>,
    control: Option<&AudioControl>,
    dev_gen: u64,
) -> windows::core::Result<bool> {
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let chosen = device.and_then(|n| inputs(&en).ok()?.into_iter().find(|(x, _)| x == n).map(|(_, d)| d));
        let dev = match chosen {
            Some(d) => d,
            None => en.GetDefaultAudioEndpoint(eCapture, eConsole)?,
        };
        let client: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
        let channels: u16 = 2;
        let rate: u32 = 48_000;
        let block = 4 * channels;
        let wfx = WAVEFORMATEXTENSIBLE {
            Format: WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
                nChannels: channels,
                nSamplesPerSec: rate,
                nAvgBytesPerSec: rate * block as u32,
                nBlockAlign: block,
                wBitsPerSample: 32,
                cbSize: 22,
            },
            Samples: WAVEFORMATEXTENSIBLE_0 {
                wValidBitsPerSample: 32,
            },
            dwChannelMask: 3,
            SubFormat: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
        };
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            200_000,
            0,
            &wfx as *const WAVEFORMATEXTENSIBLE as *const WAVEFORMATEX,
            None,
        )?;
        let event = CreateEventW(None, false, false, None)?;
        client.SetEventHandle(event)?;
        let capture: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        say("mic: capture started");
        let mut silence = Vec::<u8>::new();
        let mut sock_ok = true;
        loop {
            if quit.load(Ordering::Relaxed) {
                break;
            }
            if control.is_some_and(|c| c.input_generation() != dev_gen) {
                say("mic: input device changed live; reopening WASAPI capture");
                break;
            }
            {
                let g = gate.0.lock().unwrap();
                let on_demand = control.is_none_or(|c| c.mic_on_demand());
                if g.closed || (on_demand && !g.active) {
                    break;
                }
            }
            if WaitForSingleObject(event, 100) != WAIT_OBJECT_0 {
                continue;
            }
            loop {
                let packet = match capture.GetNextPacketSize() {
                    Ok(p) => p,
                    Err(e) => {
                        let _ = client.Stop();
                        let _ = CloseHandle(event);
                        return Err(e);
                    }
                };
                if packet == 0 {
                    break;
                }
                let mut data: *mut u8 = std::ptr::null_mut();
                let mut frames: u32 = 0;
                let mut flags: u32 = 0;
                if let Err(e) = capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None) {
                    let _ = client.Stop();
                    let _ = CloseHandle(event);
                    return Err(e);
                }
                let nbytes = frames as usize * block as usize;
                let sent = if (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 || data.is_null() {
                    if silence.len() < nbytes {
                        silence.resize(nbytes, 0);
                    }
                    send_all(s, &silence[..nbytes])
                } else {
                    let slice = std::slice::from_raw_parts(data, nbytes);
                    send_all(s, slice)
                };
                let _ = capture.ReleaseBuffer(frames);
                if !sent {
                    sock_ok = false;
                    break;
                }
            }
            if !sock_ok {
                break;
            }
        }
        let _ = client.Stop();
        let _ = CloseHandle(event);
        say("mic: capture stopped");
        Ok(sock_ok)
    }
}

/// Connects to beringia-audiod's mic port, receives 1-byte active/idle signals, and captures from WASAPI only while active.
pub fn run_mic(o: MicOptions, quit: Arc<AtomicBool>) {
    // SAFETY: COM on this thread
    if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
        say("mic: CoInitializeEx failed: no microphone");
        return;
    }
    let start = Instant::now();
    let mut last = None::<Instant>;
    while !quit.load(Ordering::Relaxed) {
        let give_up = match last {
            Some(t) => t.elapsed() > Duration::from_secs(o.idle_exit),
            None => start.elapsed() > Duration::from_secs(60),
        };
        if give_up {
            return;
        }
        let Some(s) = hvsock::connect_port(o.vm, o.port, 2000) else {
            thread::sleep(Duration::from_millis(500));
            continue;
        };
        say(&format!("mic: connected on port {}", o.port));
        let gate = Arc::new((
            Mutex::new(MicGate {
                active: false,
                closed: false,
            }),
            Condvar::new(),
        ));
        let reader = {
            let gate = gate.clone();
            thread::spawn(move || {
                let mut b = [0u8; 1];
                loop {
                    let n = recv_some(s, &mut b);
                    if n == 0 {
                        let mut g = gate.0.lock().unwrap();
                        g.active = false;
                        g.closed = true;
                        gate.1.notify_all();
                        break;
                    }
                    let mut g = gate.0.lock().unwrap();
                    g.active = b[0] != 0;
                    gate.1.notify_all();
                }
            })
        };
        loop {
            if quit.load(Ordering::Relaxed) {
                break;
            }
            let should_capture = {
                let mut g = gate.0.lock().unwrap();
                while o.control.as_ref().is_none_or(|c| c.mic_on_demand())
                    && !g.active
                    && !g.closed
                    && !quit.load(Ordering::Relaxed)
                {
                    let (ng, _) = gate.1.wait_timeout(g, Duration::from_millis(200)).unwrap();
                    g = ng;
                }
                if g.closed || quit.load(Ordering::Relaxed) {
                    break;
                }
                g.active || !o.control.as_ref().is_none_or(|c| c.mic_on_demand())
            };
            if should_capture {
                let (cur_dev, cur_gen) = match o.control.as_ref() {
                    Some(c) => c.input_snapshot(),
                    None => (o.device.clone(), 0),
                };
                match capture_while_active(s, &gate, &quit, cur_dev.as_deref(), o.control.as_ref(), cur_gen) {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(e) => {
                        say(&format!("mic: capture device: {e}; retrying in 1 s"));
                        thread::sleep(Duration::from_secs(1));
                    }
                }
            }
        }
        unsafe {
            let _ = closesocket(s);
        }
        let _ = reader.join();
        last = Some(Instant::now());
    }
}
