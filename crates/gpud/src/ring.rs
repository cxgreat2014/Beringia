// SPDX-License-Identifier: GPL-2.0-or-later
//! The stage 1 ring (native/include/beringia/ring.h, ADR 0008) as one side sees it: the same counters, framing,
//! padding and memory ordering as ring.h's inline functions, which the guest runs (the kext, the macOS client). The C
//! keeps both directions in one struct; here what only the reading thread touches ([`Rx`]) and what only the writing
//! thread touches ([`Tx`]) are apart, so that each is behind its own lock, and the shared mapping is only reached
//! through atomics and the byte rings.
use beringia_abi::{
    beringia_gpu_ring_hdr, BERINGIA_GPU_OPEN_STATE, BERINGIA_GPU_RING_MAGIC, BERINGIA_GPU_RING_VERSION,
};
use beringia_wire::{BGR_DATA_MAX, BGR_DATA_MIN, BGR_HDR_PAGE, BGR_WAIT_DATA, BGR_WAIT_SPACE};
use std::ptr::addr_of_mut;
use std::sync::atomic::{fence, AtomicBool, AtomicU32, AtomicU64, Ordering};

pub const HDR_PAGE: u64 = BGR_HDR_PAGE as u64;
pub const WAIT_DATA: u32 = BGR_WAIT_DATA;
pub const WAIT_SPACE: u32 = BGR_WAIT_SPACE;

/// data_size from ring_size by T1's rule (4096 + 2 * data_size, data_size a power of two, 64 KiB to 4 MiB); 0 if the
/// size breaks it.
pub fn data_size(ring_size: u64) -> u64 {
    let d = if ring_size > HDR_PAGE {
        (ring_size - HDR_PAGE) / 2
    } else {
        0
    };
    if d < BGR_DATA_MIN as u64 || d > BGR_DATA_MAX as u64 || !d.is_power_of_two() || HDR_PAGE + 2 * d != ring_size {
        return 0;
    }
    d
}

/// # Safety
/// `p` is valid and aligned for the life of the reference.
unsafe fn a64<'a>(p: *mut u64) -> &'a AtomicU64 {
    &*(p as *const AtomicU64)
}

/// # Safety
/// As [`a64`].
unsafe fn a32<'a>(p: *mut u32) -> &'a AtomicU32 {
    &*(p as *const AtomicU32)
}

/// The guest's first write to a new ring (the kext does it before BERINGIA_CALL_GPU_OPEN; the loopback client too).
///
/// # Safety
/// `base` maps at least [`HDR_PAGE`] writable bytes.
pub unsafe fn init_header(base: *mut u8, data_size: u64) {
    std::ptr::write_bytes(base, 0, HDR_PAGE as usize);
    let h = base as *mut beringia_gpu_ring_hdr;
    (*h).magic = BERINGIA_GPU_RING_MAGIC;
    (*h).version = BERINGIA_GPU_RING_VERSION;
    (*h).data_size = data_size as u32;
    a32(addr_of_mut!((*h).state)).store(BERINGIA_GPU_OPEN_STATE, Ordering::Release);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Header,
    Payload,
    Pad,
}

/// Where a direction's stream is within its messages.
#[derive(Default)]
pub struct Frame {
    left: u64,    // payload bytes of the current message still to come
    hdr_len: u32, // 24 (xr_hdr) or 16 (xr_ans)
    got: u32,     // header bytes seen; hdr_len while in the payload or the padding after it
    pad: u32,     // padding after the payload, set from the header, taken once left is 0
    hdr: [u8; 24],
}

impl Frame {
    /// The next stretch of the stream: its kind and how long it is at most (never 0).
    fn next(&mut self) -> (Kind, u64) {
        if self.got == self.hdr_len && self.left == 0 && self.pad == 0 {
            self.got = 0; // a message ended: the next header starts
        }
        if self.got < self.hdr_len {
            (Kind::Header, (self.hdr_len - self.got) as u64)
        } else if self.left != 0 {
            (Kind::Payload, self.left)
        } else {
            (Kind::Pad, self.pad as u64)
        }
    }

    /// `n` bytes of that stretch went by; a header's are taken from `p` (private memory: what the other side can still
    /// change is never parsed).
    fn took(&mut self, kind: Kind, p: &[u8], n: u64) {
        match kind {
            Kind::Header => {
                let g = self.got as usize;
                self.hdr[g..g + n as usize].copy_from_slice(&p[..n as usize]);
                self.got += n as u32;
                if self.got == self.hdr_len {
                    let len = u64::from_le_bytes(self.hdr[8..16].try_into().unwrap());
                    self.left = len;
                    self.pad = (len.wrapping_neg() & 7) as u32;
                }
            }
            Kind::Payload => self.left -= n,
            Kind::Pad => self.pad -= n as u32,
        }
    }

    /// Between two messages (nothing of one written but not all of it, its padding included).
    pub fn boundary(&self) -> bool {
        self.got == 0 || (self.got == self.hdr_len && self.left == 0 && self.pad == 0)
    }
}

/// What only the reading thread changes.
pub struct Rx {
    pub pos: u64, // consumed: this side's in_tail, never read back from the ring
    published: u64,
    frame: Frame,
}

/// What only the writing thread changes.
pub struct Tx {
    pub pos: u64, // written, published or not
    published: u64,
    frame: Frame,
}

impl Tx {
    /// The padding of a message whose payload is all written is still to come (the ring was full).
    pub fn pad_pending(&self) -> bool {
        self.frame.got == self.frame.hdr_len && self.frame.left == 0 && self.frame.pad != 0
    }

    pub fn boundary(&self) -> bool {
        self.frame.boundary()
    }
}

/// One side's view of a ring: the mapping's addresses, which never change.
pub struct Ring {
    hdr: *mut beringia_gpu_ring_hdr,
    inp: *mut u8,  // the byte ring this side consumes
    outp: *mut u8, // the one it produces
    size: u64,
    in_head: *mut u64,
    in_tail: *mut u64,
    out_head: *mut u64,
    out_tail: *mut u64,
    mine: *mut u32, // the sleeping words
    theirs: *mut u32,
}

impl Ring {
    /// One side's view of the ring mapped at `base` (`ring_size` bytes); None if the magic, version or sizes are not
    /// T1's. Reads the header once, and where this side left off from its own counters.
    ///
    /// # Safety
    /// `base` maps `ring_size` bytes shared with the other side for as long as the Ring is used.
    pub unsafe fn attach(base: *mut u8, ring_size: u64, guest: bool) -> Option<(Ring, Rx, Tx)> {
        let h = base as *mut beringia_gpu_ring_hdr;
        let d = data_size(ring_size);
        if d == 0
            || a32(addr_of_mut!((*h).magic)).load(Ordering::Relaxed) != BERINGIA_GPU_RING_MAGIC
            || a32(addr_of_mut!((*h).version)).load(Ordering::Relaxed) != BERINGIA_GPU_RING_VERSION
            || a32(addr_of_mut!((*h).data_size)).load(Ordering::Relaxed) as u64 != d
        {
            return None;
        }
        let tx = base.add(HDR_PAGE as usize);
        let rx = tx.add(d as usize);
        let (tx_head, tx_tail) = (addr_of_mut!((*h).tx_head), addr_of_mut!((*h).tx_tail));
        let (rx_head, rx_tail) = (addr_of_mut!((*h).rx_head), addr_of_mut!((*h).rx_tail));
        let (gs, hs) = (addr_of_mut!((*h).guest_sleeping), addr_of_mut!((*h).host_sleeping));
        let ring = if guest {
            Ring {
                hdr: h,
                inp: rx,
                outp: tx,
                size: d,
                in_head: rx_head,
                in_tail: rx_tail,
                out_head: tx_head,
                out_tail: tx_tail,
                mine: gs,
                theirs: hs,
            }
        } else {
            Ring {
                hdr: h,
                inp: tx,
                outp: rx,
                size: d,
                in_head: tx_head,
                in_tail: tx_tail,
                out_head: rx_head,
                out_tail: rx_tail,
                mine: hs,
                theirs: gs,
            }
        };
        let (rd_len, wr_len) = if guest { (16, 24) } else { (24, 16) };
        let in_pos = a64(ring.in_tail).load(Ordering::Relaxed);
        let out_pos = a64(ring.out_head).load(Ordering::Relaxed);
        let rx = Rx {
            pos: in_pos,
            published: in_pos,
            frame: Frame {
                hdr_len: rd_len,
                ..Default::default()
            },
        };
        let tx = Tx {
            pos: out_pos,
            published: out_pos,
            frame: Frame {
                hdr_len: wr_len,
                ..Default::default()
            },
        };
        Some((ring, rx, tx))
    }

    pub fn state(&self) -> u32 {
        // SAFETY: the header page is mapped for the Ring's life (attach)
        unsafe { a32(addr_of_mut!((*self.hdr).state)).load(Ordering::Acquire) }
    }

    pub fn set_state(&self, s: u32) {
        // SAFETY: as state
        unsafe { a32(addr_of_mut!((*self.hdr).state)).store(s, Ordering::Release) }
    }

    pub fn copy_from(&self, dst: &mut [u8], pos: u64) {
        let off = (pos & (self.size - 1)) as usize;
        let first = (self.size as usize - off).min(dst.len());
        // SAFETY: off + first <= size and dst.len() - first <= size: both stay within the ring this side consumes
        unsafe {
            std::ptr::copy_nonoverlapping(self.inp.add(off), dst.as_mut_ptr(), first);
            std::ptr::copy_nonoverlapping(self.inp, dst.as_mut_ptr().add(first), dst.len() - first);
        }
    }

    /// `src` None: zeros (the padding).
    fn copy_to(&self, pos: u64, src: Option<&[u8]>, n: usize) {
        let off = (pos & (self.size - 1)) as usize;
        let first = (self.size as usize - off).min(n);
        // SAFETY: as copy_from, within the ring this side produces
        unsafe {
            match src {
                None => {
                    std::ptr::write_bytes(self.outp.add(off), 0, first);
                    std::ptr::write_bytes(self.outp, 0, n - first);
                }
                Some(s) => {
                    std::ptr::copy_nonoverlapping(s.as_ptr(), self.outp.add(off), first);
                    std::ptr::copy_nonoverlapping(s.as_ptr().add(first), self.outp, n - first);
                }
            }
        }
    }

    /// Bytes published by the other side and not consumed here (one load of its head). A head that is not within
    /// data_size of this side's tail breaks the ring.
    pub fn avail(&self, rx: &Rx, broken: &AtomicBool) -> u64 {
        // SAFETY: the header is mapped
        let head = unsafe { a64(self.in_head) }.load(Ordering::Acquire);
        if head.wrapping_sub(rx.pos) > self.size {
            broken.store(true, Ordering::Relaxed);
            return 0;
        }
        head.wrapping_sub(rx.pos)
    }

    /// Room left in the ring this side produces (one load of the other side's tail).
    pub fn room(&self, tx: &Tx, broken: &AtomicBool) -> u64 {
        // SAFETY: the header is mapped
        let tail = unsafe { a64(self.out_tail) }.load(Ordering::Acquire);
        if tx.pos.wrapping_sub(tail) > self.size {
            broken.store(true, Ordering::Relaxed);
            return 0;
        }
        self.size - tx.pos.wrapping_sub(tail)
    }

    /// Something new to read past `in_pos` (cheap, for spinning).
    pub fn peek_data(&self, in_pos: u64) -> bool {
        // SAFETY: the header is mapped
        unsafe { a64(self.in_head) }.load(Ordering::Acquire) != in_pos
    }

    /// Some room to write at `out_pos` (cheap, for spinning).
    pub fn peek_room(&self, out_pos: u64) -> bool {
        // SAFETY: the header is mapped
        out_pos.wrapping_sub(unsafe { a64(self.out_tail) }.load(Ordering::Acquire)) != self.size
    }

    /// Copies up to dst.len() bytes of the message stream into `dst`, leaving out each message's padding. Returns how
    /// many (0: nothing new, or the ring broke). The tail is stored by [`Ring::consumed`].
    pub fn read(&self, rx: &mut Rx, dst: &mut [u8], broken: &AtomicBool) -> usize {
        let mut avail = self.avail(rx, broken);
        let mut done = 0usize;
        while avail != 0 {
            let (kind, k) = rx.frame.next();
            let k = if kind == Kind::Pad {
                let k = k.min(avail);
                rx.frame.took(kind, &[], k);
                k
            } else {
                if done == dst.len() {
                    break;
                }
                let k = k.min(avail).min((dst.len() - done) as u64);
                let part = &mut dst[done..done + k as usize];
                self.copy_from(part, rx.pos);
                rx.frame.took(kind, part, k);
                done += k as usize;
                k
            };
            rx.pos = rx.pos.wrapping_add(k);
            avail -= k;
        }
        done
    }

    /// Stores this side's tail after [`Ring::read`]. True: ring the other side (it may wait for room).
    pub fn consumed(&self, rx: &mut Rx) -> bool {
        if rx.published == rx.pos {
            return false;
        }
        rx.published = rx.pos;
        // SAFETY: the header is mapped
        unsafe {
            a64(self.in_tail).store(rx.pos, Ordering::Release);
            fence(Ordering::SeqCst);
            a32(self.theirs).load(Ordering::Relaxed) & WAIT_SPACE != 0
        }
    }

    /// Copies up to src.len() bytes of the message stream from `src` into the ring, with each message's padding.
    /// Returns how many of src's bytes it took (fewer when the ring is full). Publishes nothing: [`Ring::publish`].
    pub fn write(&self, tx: &mut Tx, src: &[u8], broken: &AtomicBool) -> usize {
        let mut room = self.room(tx, broken);
        let mut done = 0usize;
        while room != 0 {
            let (kind, k) = tx.frame.next();
            let k = if kind == Kind::Pad {
                let k = k.min(room);
                self.copy_to(tx.pos, None, k as usize);
                tx.frame.took(kind, &[], k);
                k
            } else {
                if done == src.len() {
                    break;
                }
                let k = k.min(room).min((src.len() - done) as u64);
                let part = &src[done..done + k as usize];
                self.copy_to(tx.pos, Some(part), k as usize);
                tx.frame.took(kind, part, k);
                done += k as usize;
                k
            };
            tx.pos = tx.pos.wrapping_add(k);
            room -= k;
        }
        done
    }

    /// Publishes what [`Ring::write`] wrote. True: ring the other side (it may wait for data).
    pub fn publish(&self, tx: &mut Tx) -> bool {
        if tx.published == tx.pos {
            return false;
        }
        tx.published = tx.pos;
        // SAFETY: the header is mapped
        unsafe {
            a64(self.out_head).store(tx.pos, Ordering::Release);
            fence(Ordering::SeqCst);
            a32(self.theirs).load(Ordering::Relaxed) & WAIT_DATA != 0
        }
    }

    /// Before sleeping for `what` (WAIT_*): announce it, ordered before the caller's last check of the other side's
    /// counter.
    pub fn sleep_begin(&self, what: u32) {
        // SAFETY: the header is mapped
        unsafe { a32(self.mine) }.fetch_or(what, Ordering::SeqCst);
        fence(Ordering::SeqCst);
    }

    /// After waking: take it back.
    pub fn sleep_end(&self, what: u32) {
        // SAFETY: the header is mapped
        unsafe { a32(self.mine) }.fetch_and(!what, Ordering::Relaxed);
    }
}
