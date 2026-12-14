// SPDX-License-Identifier: GPL-2.0-only
//! The Windows half: the AF_HYPERV connection to beringia-audiod and the WASAPI stream, on threads of
//! beringia-windows.exe. It connects, and connects again, until the run ends: after a connection it gives up once none
//! has been possible for 10 s (the run is over), before the first one after 60 s.
use super::jitter::Jitter;
use super::wire::{parse_hello, Decoder, HELLO_LEN};
use crate::hvsock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use windows::core::GUID;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    eConsole, eRender, IAudioClient, IAudioRenderClient, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, DEVICE_STATE_ACTIVE, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
    WAVEFORMATEXTENSIBLE_0,
};
use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows::Win32::Networking::WinSock::{closesocket, recv, SEND_RECV_FLAGS, SOCKET};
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
    let net = {
        let (jitter, done, quit) = (jitter.clone(), done.clone(), quit.clone());
        thread::spawn(move || {
            network(&o, &jitter, &quit);
            *done.lock().unwrap() = true;
        })
    };
    // the stream's format is beringia-audiod's (native/include/beringia/abi.h): 48 000 Hz, two channels
    while !*done.lock().unwrap() && !quit.load(Ordering::Relaxed) {
        if let Err(e) = play(&jitter, &done, 48000, 2, device.as_deref()) {
            say(&format!("the output device: {e}; trying again in 1 s"));
            thread::sleep(Duration::from_secs(1));
        }
    }
    *done.lock().unwrap() = true;
    let _ = net.join();
}
