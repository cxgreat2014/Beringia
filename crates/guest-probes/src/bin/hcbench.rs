// SPDX-License-Identifier: GPL-2.0-only
//! hcbench: the kernel paths a hosted CPU pays for, timed from user space; builds for both macOS and Linux so the
//! two can be compared on one machine. Replaces tools/macos/hcbench.c.

use std::ffi::c_char;
use std::io::Write;
use std::ptr;
use std::sync::{Arc, Condvar, Mutex};

#[cfg(target_os = "macos")]
const TRUE_PATH: &std::ffi::CStr = c"/usr/bin/true";
#[cfg(not(target_os = "macos"))]
const TRUE_PATH: &std::ffi::CStr = c"/bin/true";

extern "C" {
    static environ: *const *const c_char;
}

fn now_ns() -> f64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as f64 * 1e9 + ts.tv_nsec as f64
}

fn die(what: &str) -> ! {
    eprintln!("{what}: {}", std::io::Error::last_os_error());
    std::process::exit(1);
}

fn report(name: &str, ns: f64, rounds: i64) {
    if ns >= 100_000.0 {
        println!("{name:<8} {:10.1} us ({rounds} rounds)", ns / 1000.0);
    } else {
        println!("{name:<8} {:10.1} ns ({rounds} rounds)", ns);
    }
    let _ = std::io::stdout().flush();
}

fn t_getppid(n: i64) -> f64 {
    let t0 = now_ns();
    for _ in 0..n {
        unsafe {
            libc::getppid();
        }
    }
    (now_ns() - t0) / n as f64
}

fn t_pipe(n: i64) -> f64 {
    unsafe {
        let mut a = [0; 2];
        let mut b = [0; 2];
        if libc::pipe(a.as_mut_ptr()) != 0 || libc::pipe(b.as_mut_ptr()) != 0 {
            die("pipe");
        }
        let pid = libc::fork();
        if pid < 0 {
            die("fork");
        }
        if pid == 0 {
            libc::close(a[1]);
            libc::close(b[0]);
            let mut c = 0u8;
            loop {
                if libc::read(a[0], &mut c as *mut u8 as *mut libc::c_void, 1) != 1 {
                    libc::_exit(0);
                }
                if libc::write(b[1], &c as *const u8 as *const libc::c_void, 1) != 1 {
                    libc::_exit(1);
                }
            }
        }
        libc::close(a[0]);
        libc::close(b[1]);
        let mut c = 0u8;
        let t0 = now_ns();
        for _ in 0..n {
            if libc::write(a[1], &c as *const u8 as *const libc::c_void, 1) != 1
                || libc::read(b[0], &mut c as *mut u8 as *mut libc::c_void, 1) != 1
            {
                die("pipe round trip");
            }
        }
        let t = (now_ns() - t0) / n as f64;
        libc::close(a[1]);
        libc::waitpid(pid, ptr::null_mut(), 0);
        libc::close(b[0]);
        t
    }
}

fn t_fork(n: i64) -> f64 {
    let t0 = now_ns();
    unsafe {
        for _ in 0..n {
            let pid = libc::fork();
            if pid < 0 {
                die("fork");
            }
            if pid == 0 {
                libc::_exit(0);
            }
            if libc::waitpid(pid, ptr::null_mut(), 0) != pid {
                die("waitpid");
            }
        }
    }
    (now_ns() - t0) / n as f64
}

fn t_spawn(n: i64) -> f64 {
    let argv: [*mut c_char; 2] = [c"true".as_ptr() as *mut c_char, ptr::null_mut()];
    let t0 = now_ns();
    unsafe {
        for _ in 0..n {
            let mut pid: libc::pid_t = 0;
            let err = libc::posix_spawn(
                &mut pid,
                TRUE_PATH.as_ptr(),
                ptr::null(),
                ptr::null(),
                argv.as_ptr(),
                environ as *const *mut c_char,
            );
            if err != 0 {
                eprintln!("posix_spawn: {}", std::io::Error::from_raw_os_error(err));
                std::process::exit(1);
            }
            if libc::waitpid(pid, ptr::null_mut(), 0) != pid {
                die("waitpid");
            }
        }
    }
    (now_ns() - t0) / n as f64
}

fn t_mmap(n: i64) -> f64 {
    let t0 = now_ns();
    unsafe {
        for _ in 0..n {
            let p = libc::mmap(
                ptr::null_mut(),
                64 << 10,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANON,
                -1,
                0,
            );
            if p == libc::MAP_FAILED {
                die("mmap");
            }
            libc::munmap(p, 64 << 10);
        }
    }
    (now_ns() - t0) / n as f64
}

fn t_fault(n: i64) -> f64 {
    let len = 64usize << 20;
    let pg = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as usize;
    let mut total = 0.0;
    unsafe {
        for _ in 0..n {
            let p = libc::mmap(
                ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANON,
                -1,
                0,
            );
            if p == libc::MAP_FAILED {
                die("mmap");
            }
            let base = p as *mut u8;
            let t0 = now_ns();
            let mut off = 0;
            while off < len {
                ptr::write_volatile(base.add(off), 1);
                off += pg;
            }
            total += now_ns() - t0;
            libc::munmap(p, len);
        }
    }
    total / (n as f64 * (len / pg) as f64)
}

#[cfg(target_os = "macos")]
fn own_cpu(tag: i32) {
    const THREAD_AFFINITY_POLICY: u32 = 4;
    extern "C" {
        fn mach_thread_self() -> u32;
        fn thread_policy_set(thread: u32, flavor: u32, info: *const i32, count: u32) -> i32;
    }
    unsafe {
        thread_policy_set(mach_thread_self(), THREAD_AFFINITY_POLICY, &tag, 1);
    }
}

#[cfg(not(target_os = "macos"))]
fn own_cpu(_tag: i32) {}

fn t_threads(n: i64) -> f64 {
    own_cpu(1);
    struct Shared {
        turn: i64,
        left: i64,
    }
    let state = Arc::new((Mutex::new(Shared { turn: 0, left: n }), Condvar::new(), Condvar::new()));
    let s2 = state.clone();
    let b = std::thread::spawn(move || {
        own_cpu(2);
        let (mu, to_b, to_a) = &*s2;
        let mut g = mu.lock().unwrap();
        while g.left > 0 {
            while g.turn != 1 && g.left > 0 {
                g = to_b.wait(g).unwrap();
            }
            if g.left <= 0 {
                break;
            }
            g.turn = 0;
            to_a.notify_one();
        }
    });
    let (mu, to_b, to_a) = &*state;
    let t0 = now_ns();
    {
        let mut g = mu.lock().unwrap();
        for _ in 0..n {
            g.turn = 1;
            to_b.notify_one();
            while g.turn != 0 {
                g = to_a.wait(g).unwrap();
            }
        }
        g.left = 0;
        to_b.notify_one();
    }
    let t = (now_ns() - t0) / n as f64;
    let _ = b.join();
    t
}

struct Case {
    name: &'static str,
    f: fn(i64) -> f64,
    rounds: i64,
    quick_rounds: i64,
}

const CASES: &[Case] = &[
    Case {
        name: "getppid",
        f: t_getppid,
        rounds: 1_000_000,
        quick_rounds: 100_000,
    },
    Case {
        name: "pipe",
        f: t_pipe,
        rounds: 20_000,
        quick_rounds: 2_000,
    },
    Case {
        name: "fork",
        f: t_fork,
        rounds: 300,
        quick_rounds: 50,
    },
    Case {
        name: "spawn",
        f: t_spawn,
        rounds: 200,
        quick_rounds: 30,
    },
    Case {
        name: "mmap",
        f: t_mmap,
        rounds: 20_000,
        quick_rounds: 2_000,
    },
    Case {
        name: "fault",
        f: t_fault,
        rounds: 8,
        quick_rounds: 2,
    },
    Case {
        name: "threads",
        f: t_threads,
        rounds: 20_000,
        quick_rounds: 2_000,
    },
];

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let quick = if args.first().map(String::as_str) == Some("-q") {
        args.remove(0);
        true
    } else {
        false
    };
    let mut any = false;
    for c in CASES {
        let want = args.is_empty() || args.iter().any(|a| a == c.name);
        if !want {
            continue;
        }
        any = true;
        let n = if quick { c.quick_rounds } else { c.rounds };
        (c.f)((n / 10).max(1));
        report(c.name, (c.f)(n), n);
    }
    if !any {
        eprintln!("hcbench: no test named so (getppid pipe fork spawn mmap fault threads)");
        std::process::exit(2);
    }
}
