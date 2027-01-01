//! Anonymous in-memory IPC between the parent shell and the forked `zpty`
//! completion worker.
//!
//! Uses a single anonymous `MAP_SHARED` control page (for zero-syscall inline
//! request passing + atomic lengths/generations) paired with two Linux
//! `memfd_create` descriptors (for spilled large requests and arbitrary-size
//! `compadd` reply streams).
//!
//! Properties:
//! - Zero filesystem paths (never touches `/tmp` or `XDG_RUNTIME_DIR`).
//! - Immune to `systemd-tmpfiles` or stray `rm -rf` cleanup.
//! - Automatically reclaimed by the kernel when parent and worker exit,
//!   even on `SIGKILL`.
//! - Marked `CLOEXEC` so external commands (`git`, `ls`, `ssh`, ...) never
//!   inherit the descriptors, while `zpty -b` (fork without exec) does.
//!
//! On platforms where this fast path is unavailable, [`init`] returns `None`
//! and `zsh/completion.zsh` transparently falls back to its temp-file path.

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
mod imp {
    use std::ffi::{c_char, c_int, c_uint, c_void};
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU64, Ordering, fence};

    const PROT_READ: c_int = 1;
    const PROT_WRITE: c_int = 2;
    const MAP_SHARED: c_int = 1;
    const MAP_ANONYMOUS: c_int = 0x20;
    const MAP_FAILED: *mut c_void = usize::MAX as *mut c_void;

    const MFD_CLOEXEC: c_uint = 0x0001;
    const F_DUPFD_CLOEXEC: c_int = 1030;
    const MIN_SAFE_FD: c_int = 20;

    const SEEK_SET: c_int = 0;
    const SEEK_CUR: c_int = 1;

    const PAGE_SIZE: usize = 4096;
    const HEADER_SIZE: usize = 64;
    const SLOT_SIZE: usize = (PAGE_SIZE - HEADER_SIZE) / 2; // 2016 bytes per inline slot
    const SPILL_BIT: u64 = 1 << 63;

    #[repr(C)]
    struct SharedCtrl {
        req_seq: AtomicU64,
        req_active: AtomicU64,
        req_gen: AtomicU64,
        slot_len: [AtomicU64; 2],
        reply_len: AtomicU64,
        _pad: [u64; 2],
    }

    const _: () = assert!(core::mem::size_of::<SharedCtrl>() == HEADER_SIZE);

    #[derive(Debug)]
    struct IpcHandle {
        ctrl: *mut u8,
        req_fd: c_int,
        reply_fd: c_int,
    }

    // Safety: `ctrl` points to a process-shared anonymous mmap page whose
    // header uses cross-process atomics; `req_fd`/`reply_fd` are valid for the
    // lifetime of the process (never closed while alive).
    unsafe impl Send for IpcHandle {}
    unsafe impl Sync for IpcHandle {}

    static IPC: OnceLock<IpcHandle> = OnceLock::new();

    unsafe extern "C" {
        fn mmap(
            addr: *mut c_void,
            length: usize,
            prot: c_int,
            flags: c_int,
            fd: c_int,
            offset: i64,
        ) -> *mut c_void;
        fn munmap(addr: *mut c_void, length: usize) -> c_int;
        fn memfd_create(name: *const c_char, flags: c_uint) -> c_int;
        fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
        fn close(fd: c_int) -> c_int;
        fn lseek(fd: c_int, offset: i64, whence: c_int) -> i64;
        fn ftruncate(fd: c_int, length: i64) -> c_int;
        fn pread(fd: c_int, buf: *mut c_void, count: usize, offset: i64) -> isize;
        fn pwrite(fd: c_int, buf: *const c_void, count: usize, offset: i64) -> isize;
    }

    fn make_memfd(name: &std::ffi::CStr) -> Option<c_int> {
        // Safety: `name` is NUL-terminated; `MFD_CLOEXEC` is valid on Linux.
        let raw = unsafe { memfd_create(name.as_ptr(), MFD_CLOEXEC) };
        if raw < 0 {
            return None;
        }
        // Move to >= 20 so shell redirections like `3>&1` never collide.
        // Safety: `raw` is a valid open fd; `F_DUPFD_CLOEXEC` takes a c_int arg.
        let high = unsafe { fcntl(raw, F_DUPFD_CLOEXEC, MIN_SAFE_FD) };
        if high >= 0 {
            unsafe {
                close(raw);
            }
            Some(high)
        } else {
            Some(raw)
        }
    }

    #[inline]
    fn ctrl_ref(h: &IpcHandle) -> &SharedCtrl {
        // Safety: `h.ctrl` is page-aligned and holds an initialized `SharedCtrl`.
        unsafe { &*(h.ctrl.cast::<SharedCtrl>()) }
    }

    #[inline]
    fn slot_ptr(h: &IpcHandle, slot: usize) -> *mut u8 {
        // Safety: `slot` is 0 or 1 and lies within the 4096-byte mapping.
        unsafe { h.ctrl.add(HEADER_SIZE + slot * SLOT_SIZE) }
    }

    #[inline]
    unsafe fn volatile_copy_to(dst: *mut u8, src: &[u8]) {
        for (i, &b) in src.iter().enumerate() {
            unsafe {
                dst.add(i).write_volatile(b);
            }
        }
    }

    #[inline]
    unsafe fn volatile_copy_from(src: *const u8, dst: &mut Vec<u8>, len: usize) {
        dst.clear();
        dst.reserve(len);
        let out = dst.as_mut_ptr();
        for i in 0..len {
            unsafe {
                out.add(i).write(src.add(i).read_volatile());
            }
        }
        unsafe {
            dst.set_len(len);
        }
    }

    fn pwrite_all(fd: c_int, mut data: &[u8], mut offset: i64) -> bool {
        while !data.is_empty() {
            // Safety: valid fd and readable slice buffer.
            let n = unsafe { pwrite(fd, data.as_ptr().cast(), data.len(), offset) };
            if n <= 0 {
                return false;
            }
            let n = n as usize;
            data = &data[n..];
            offset += n as i64;
        }
        true
    }

    fn pread_exact_into(fd: c_int, out: &mut Vec<u8>, len: usize) -> bool {
        out.clear();
        out.resize(len, 0);
        let mut done = 0usize;
        while done < len {
            // Safety: valid fd and writable slice tail.
            let n = unsafe {
                pread(
                    fd,
                    out[done..].as_mut_ptr().cast(),
                    len - done,
                    done as i64,
                )
            };
            if n <= 0 {
                out.clear();
                return false;
            }
            done += n as usize;
        }
        true
    }

    /// Initialize (or return existing) shared IPC channel.
    /// Returns `(req_fd, reply_fd)`.
    pub fn init() -> Option<(i32, i32)> {
        if let Some(h) = IPC.get() {
            return Some((h.req_fd, h.reply_fd));
        }

        let req_fd = make_memfd(c"zsh-pulse-ta-req")?;
        let Some(reply_fd) = make_memfd(c"zsh-pulse-ta-reply") else {
            unsafe {
                close(req_fd);
            }
            return None;
        };

        // Safety: anonymous shared mapping of one zero-initialized page.
        let ptr = unsafe {
            mmap(
                core::ptr::null_mut(),
                PAGE_SIZE,
                PROT_READ | PROT_WRITE,
                MAP_SHARED | MAP_ANONYMOUS,
                -1,
                0,
            )
        };
        if ptr == MAP_FAILED || ptr.is_null() {
            unsafe {
                close(req_fd);
                close(reply_fd);
            }
            return None;
        }

        // Kernel zero-fills MAP_ANONYMOUS pages, so all atomics start at 0.
        let handle = IpcHandle {
            ctrl: ptr.cast::<u8>(),
            req_fd,
            reply_fd,
        };
        match IPC.set(handle) {
            Ok(()) => Some((req_fd, reply_fd)),
            Err(dup) => {
                unsafe {
                    munmap(dup.ctrl.cast(), PAGE_SIZE);
                    close(dup.req_fd);
                    close(dup.reply_fd);
                }
                let h = IPC.get()?;
                Some((h.req_fd, h.reply_fd))
            }
        }
    }

    /// Write a request snapshot from the parent shell.
    pub fn write_req(generation: u64, payload: &[u8]) -> bool {
        let Some(h) = IPC.get() else {
            return false;
        };
        let ctrl = ctrl_ref(h);
        let active = (ctrl.req_active.load(Ordering::Relaxed) & 1) as usize;
        let next = active ^ 1;

        let encoded_len = if payload.len() <= SLOT_SIZE {
            // Safety: `next` is the inactive slot; parent is the sole writer.
            unsafe {
                volatile_copy_to(slot_ptr(h, next), payload);
            }
            payload.len() as u64
        } else {
            if !pwrite_all(h.req_fd, payload, 0) {
                return false;
            }
            (payload.len() as u64) | SPILL_BIT
        };

        ctrl.slot_len[next].store(encoded_len, Ordering::Release);
        ctrl.req_active.store(next as u64, Ordering::Release);
        let next_seq = ctrl.req_seq.load(Ordering::Relaxed).wrapping_add(1);
        ctrl.req_seq.store(next_seq, Ordering::Release);
        ctrl.req_gen.store(generation, Ordering::Release);
        true
    }

    /// Read the latest request snapshot inside the worker.
    pub fn read_req(out: &mut Vec<u8>) -> bool {
        let Some(h) = IPC.get() else {
            return false;
        };
        let ctrl = ctrl_ref(h);
        for _ in 0..8 {
            let s1 = ctrl.req_seq.load(Ordering::Acquire);
            if s1 == 0 {
                return false;
            }
            let slot = (ctrl.req_active.load(Ordering::Acquire) & 1) as usize;
            let raw_len = ctrl.slot_len[slot].load(Ordering::Acquire);
            let is_spill = (raw_len & SPILL_BIT) != 0;
            let len = (raw_len & !SPILL_BIT) as usize;

            if is_spill {
                if !pread_exact_into(h.req_fd, out, len) {
                    return false;
                }
            } else if len <= SLOT_SIZE {
                // Safety: `slot` is 0 or 1 and `len <= SLOT_SIZE`.
                unsafe {
                    volatile_copy_from(slot_ptr(h, slot), out, len);
                }
            } else {
                return false;
            }

            fence(Ordering::Acquire);
            let s2 = ctrl.req_seq.load(Ordering::Acquire);
            if s1 == s2 {
                return true;
            }
        }
        false
    }

    /// Lock-free check whether the parent has published a request generation
    /// different from `last_done_gen`.
    pub fn has_newer_req(last_done_gen: u64) -> bool {
        let Some(h) = IPC.get() else {
            return false;
        };
        let g = ctrl_ref(h).req_gen.load(Ordering::Acquire);
        g != 0 && g != last_done_gen
    }

    /// Reset the reply memfd offset to 0 before a worker completion run.
    pub fn reply_reset() -> bool {
        let Some(h) = IPC.get() else {
            return false;
        };
        ctrl_ref(h).reply_len.store(0, Ordering::Release);
        // Safety: valid open memfd.
        unsafe { lseek(h.reply_fd, 0, SEEK_SET) == 0 }
    }

    /// Finalize the reply memfd after a worker completion run: truncates to the
    /// exact written offset so Zsh `<&$fd` sees EOF at the right boundary, and
    /// publishes the byte count.
    pub fn reply_commit() -> bool {
        let Some(h) = IPC.get() else {
            return false;
        };
        // Safety: valid open memfd.
        let pos = unsafe { lseek(h.reply_fd, 0, SEEK_CUR) };
        if pos < 0 {
            return false;
        }
        if unsafe { ftruncate(h.reply_fd, pos) } != 0 {
            return false;
        }
        ctrl_ref(h).reply_len.store(pos as u64, Ordering::Release);
        true
    }

    /// Read the committed reply bytes from offset 0 without disturbing the
    /// worker, and rewind `reply_fd` to 0 so Zsh's `apply_widget` can read it.
    pub fn reply_read_and_rewind(out: &mut Vec<u8>) -> bool {
        let Some(h) = IPC.get() else {
            return false;
        };
        let len = ctrl_ref(h).reply_len.load(Ordering::Acquire) as usize;
        if len == 0 {
            out.clear();
            unsafe {
                lseek(h.reply_fd, 0, SEEK_SET);
            }
            return true;
        }
        if !pread_exact_into(h.reply_fd, out, len) {
            return false;
        }
        // Safety: valid open memfd.
        unsafe { lseek(h.reply_fd, 0, SEEK_SET) == 0 }
    }
}

#[cfg(not(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
)))]
mod imp {
    pub fn init() -> Option<(i32, i32)> {
        None
    }

    pub fn write_req(_gen: u64, _payload: &[u8]) -> bool {
        false
    }

    pub fn read_req(_out: &mut Vec<u8>) -> bool {
        false
    }

    pub fn has_newer_req(_last_done_gen: u64) -> bool {
        false
    }

    pub fn reply_reset() -> bool {
        false
    }

    pub fn reply_commit() -> bool {
        false
    }

    pub fn reply_read_and_rewind(_out: &mut Vec<u8>) -> bool {
        false
    }
}

pub use imp::{
    has_newer_req, init, read_req, reply_commit, reply_read_and_rewind, reply_reset, write_req,
};
