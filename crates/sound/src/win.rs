// SPDX-License-Identifier: GPL-2.0-only
//! The Windows half: the AF_HYPERV connection to beringia-audiod and the WASAPI stream.
use beringia_sound::jitter::Jitter;
use beringia_sound::wire::{parse_hello, Decoder, HELLO_LEN};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use windows::core::GUID;
use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    eConsole, eRender, IAudioClient, IAudioRenderClient, IMMDeviceEnumerator, MMDeviceEnumerator,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVEFORMATEXTENSIBLE_0,
};
use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows::Win32::Networking::WinSock::{
    closesocket, connect, recv, socket, WSAStartup, SEND_RECV_FLAGS, SOCKADDR, SOCKET, SOCKET_ERROR,
    WINSOCK_SOCKET_TYPE, WSADATA,
};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

const AF_HYPERV: u16 = 34;
const HV_PROTOCOL_RAW: i32 = 1;
const SOCK_STREAM: WINSOCK_SOCKET_TYPE = WINSOCK_SOCKET_TYPE(1);
/// The service id of AF_VSOCK port N: this template with Data1 = N (WSL's src/windows/common/hvsocket.cpp).
const HV_GUID_VSOCK_TEMPLATE: u128 = 0x00000000_facb_11e6_bd58_64006a7986d3;

#[repr(C)]
struct SockaddrHv {
    family: u16,
    reserved: u16,
    vm_id: GUID,
    service_id: GUID,
}

struct Options {
    vm: GUID,
    port: u32,
    target_ms: u32,
    max_ms: u32,
    idle_exit: u64,
}

fn parse_guid(s: &str) -> Option<GUID> {
    let hex: String = s.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if hex.len() != 32 || s.trim_matches(|c| c == '{' || c == '}').len() != 36 {
        return None;
    }
    u128::from_str_radix(&hex, 16).ok().map(GUID::from_u128)
}

fn options() -> Result<Options, String> {
    let mut o = Options {
        vm: GUID::zeroed(),
        port: 0,
        target_ms: 40,
        max_ms: 150,
        idle_exit: 10,
    };
    let mut vm = None;
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        let v = args.get(i + 1).ok_or(format!("{} needs a value", args[i]))?;
        let num = || v.parse::<u32>().map_err(|_| format!("{}: not a number: {v}", args[i]));
        match args[i].as_str() {
            "--vm" => vm = Some(parse_guid(v).ok_or(format!("--vm: not a GUID: {v}"))?),
            "--port" => o.port = num()?,
            "--target-ms" => o.target_ms = num()?,
            "--max-ms" => o.max_ms = num()?,
            "--idle-exit" => o.idle_exit = num()? as u64,
            a => return Err(format!("unknown argument {a}")),
        }
        i += 2;
    }
    o.vm = vm.ok_or("--vm VM-GUID is needed (wslinfo --vm-id)")?;
    if o.port == 0 || !(5..=500).contains(&o.target_ms) || o.max_ms <= o.target_ms {
        return Err("--port is needed; --target-ms 5..500 and under --max-ms".into());
    }
    Ok(o)
}

fn say(msg: &str) {
    eprintln!("beringia-sound: {msg}");
}

/// One connection to beringia-audiod, or None.
fn connect_audiod(o: &Options) -> Option<SOCKET> {
    unsafe {
        let s = socket(AF_HYPERV as i32, SOCK_STREAM, HV_PROTOCOL_RAW).ok()?;
        let addr = SockaddrHv {
            family: AF_HYPERV,
            reserved: 0,
            vm_id: o.vm,
            service_id: GUID::from_u128(HV_GUID_VSOCK_TEMPLATE | ((o.port as u128) << 96)),
        };
        if connect(
            s,
            &addr as *const SockaddrHv as *const SOCKADDR,
            std::mem::size_of::<SockaddrHv>() as i32,
        ) == SOCKET_ERROR
        {
            let _ = closesocket(s);
            return None;
        }
        // no receive timeout: macOS is silent for as long as it likes, and the run's end closes the connection
        // (beringia-audiod exits) or resets it (the VM stopped)
        Some(s)
    }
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
fn network(o: &Options, jitter: &Mutex<Option<Jitter>>) {
    let start = Instant::now();
    let mut last = None::<Instant>;
    loop {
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

/// Plays what the jitter buffer holds on the default output device until `done`; Err when the device went away.
fn play(jitter: &Mutex<Option<Jitter>>, done: &Mutex<bool>, rate: u32, channels: u16) -> windows::core::Result<()> {
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let dev = en.GetDefaultAudioEndpoint(eRender, eConsole)?;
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

pub fn main() -> i32 {
    let o = match options() {
        Ok(o) => o,
        Err(e) => {
            say(&e);
            eprintln!(
                "usage: beringia-sound.exe --vm VM-GUID --port PORT [--target-ms 40] [--max-ms 150] [--idle-exit 10]"
            );
            return 2;
        }
    };
    unsafe {
        let mut data = WSADATA::default();
        if WSAStartup(0x0202, &mut data) != 0 {
            say("WSAStartup failed");
            return 1;
        }
        if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
            say("CoInitializeEx failed");
            return 1;
        }
    }
    let jitter = Arc::new(Mutex::new(None::<Jitter>));
    let done = Arc::new(Mutex::new(false));
    let net = {
        let (jitter, done) = (jitter.clone(), done.clone());
        thread::spawn(move || {
            network(&o, &jitter);
            *done.lock().unwrap() = true;
        })
    };
    // the stream's format is beringia-audiod's (native/include/beringia/abi.h): 48 000 Hz, two channels
    while !*done.lock().unwrap() {
        if let Err(e) = play(&jitter, &done, 48000, 2) {
            say(&format!("the output device: {e}; trying again in 1 s"));
            thread::sleep(Duration::from_secs(1));
        }
    }
    let _ = net.join();
    0
}
