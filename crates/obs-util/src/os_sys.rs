//! S-023 (P1-06.2/.3): the machine-query half of `platform-nix.c` —
//! free space, system/process memory, core counts, CPU usage, UUID,
//! emulation/plugin status, cwd — plus the `getcwd`/`chdir`/breakpoint
//! one-liners. These are the ports `platform-nix.c`'s remaining exercised
//! surface needed when the file joins the conformance swap set (the sleep
//! family lives in [`crate::os_time`], the file/dir/path families in
//! `os_fs`/`os_dir`/`os_paths`/`os_proc`).
//!
//! Faithfulness notes (the C reference is `platform-nix.c`, 33.0.1):
//! - `os_get_proc_memory_usage`/`os_get_proc_virtual_size` keep the C
//!   quirk that `virtual_size` is in PAGES (`statm`'s second field, not
//!   multiplied by the page size — only `resident_size` is); the
//!   conformance vector only checks positivity, the quirk stays.
//! - `os_get_sys_total_size` caches like the C `total_memory` static;
//!   `os_get_sys_free_size` does not.
//! - `os_generate_uuid` produces a v4 UUID (random bytes via
//!   `getrandom(2)` + the version/variant bits) in the lowercase
//!   `uuid_unparse_lower` form — the vector pins format/version/variant/
//!   distinctness, not the RNG source (no libuuid link dependency).
//! - The core counts keep the C `/proc/cpuinfo` parse (physical = sum of
//!   `cpu cores` per unique `physical id`; fallback: logical).

use std::ffi::CStr;
use std::os::raw::c_char;

/// S-023 `os_get_free_space(path)`: `statvfs`; on success
/// `f_bsize * f_bfree`, on failure the `statvfs` return (`-1`).
pub fn os_get_free_space(path: Option<&CStr>) -> i64 {
    let Some(path) = path else {
        return -1;
    };
    // SAFETY: `info` is plain C storage filled by `statvfs` on success;
    // `path` is a valid NUL-terminated path for the call.
    let mut info: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `path` is a valid NUL-terminated path (caller contract);
    // `info` is the zeroed storage above.
    let ret = unsafe { libc::statvfs(path.as_ptr(), &mut info) };
    if ret == 0 {
        info.f_bsize as i64 * info.f_bfree as i64
    } else {
        ret as i64
    }
}

/// S-023 `os_get_sys_free_size()`: `sysinfo`; `(freeram + bufferram) *
/// mem_unit`, 0 on failure.
pub fn os_get_sys_free_size() -> u64 {
    // SAFETY: plain C storage filled by `sysinfo` on success.
    let mut info: libc::sysinfo = unsafe { std::mem::zeroed() };
    // SAFETY: `info` is the zeroed storage above; `sysinfo` fills it on
    // success.
    if unsafe { libc::sysinfo(&mut info) } < 0 {
        return 0;
    }
    (info.freeram as u64 + info.bufferram as u64) * info.mem_unit as u64
}

/// S-023 `os_get_sys_total_size()`: `sysinfo` `totalram * mem_unit`,
/// cached on first success like the C `total_memory` static (0 until a
/// successful `sysinfo`).
pub fn os_get_sys_total_size() -> u64 {
    use std::sync::OnceLock;
    static TOTAL: OnceLock<u64> = OnceLock::new();
    *TOTAL.get_or_init(|| {
        // SAFETY: plain C storage filled by `sysinfo` on success.
        let mut info: libc::sysinfo = unsafe { std::mem::zeroed() };
        // SAFETY: `info` is the zeroed storage above; `sysinfo` fills it
        // on success.
        if unsafe { libc::sysinfo(&mut info) } < 0 {
            return 0;
        }
        info.totalram as u64 * info.mem_unit as u64
    })
}

/// C `struct os_proc_memory_usage` (platform.h): the two sizes in bytes
/// — but see the module docs: `virtual_size` keeps the C page-count
/// quirk.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
pub struct OsProcMemoryUsage {
    pub resident_size: u64,
    pub virtual_size: u64,
}

/// The `statm` fields the C reference reads (seven `unsigned long`s; the
/// C `fscanf` format reads exactly seven).
fn read_statm() -> Option<[u64; 7]> {
    let text = std::fs::read("/proc/self/statm").ok()?;
    let fields: Vec<u64> = text
        .split(|b| *b == b' ' || *b == b'\n')
        .filter(|s| !s.is_empty())
        .take(7)
        .filter_map(|s| std::str::from_utf8(s).ok()?.parse().ok())
        .collect();
    if fields.len() == 7 {
        Some(fields.try_into().ok()?)
    } else {
        None
    }
}

fn page_size() -> u64 {
    // SAFETY: `sysconf(_SC_PAGESIZE)` returns the page size (> 0 on every
    // supported target).
    let ps = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if ps > 0 { ps as u64 } else { 4096 }
}

/// S-023 `os_get_proc_memory_usage(usage)`: `/proc/self/statm`;
/// `resident_size = resident_pages * page_size`, `virtual_size =
/// virtual_pages` (the C quirk — pages, not bytes). `None` when the file
/// cannot be read or has fewer than seven fields.
pub fn os_get_proc_memory_usage() -> Option<OsProcMemoryUsage> {
    let m = read_statm()?;
    Some(OsProcMemoryUsage {
        resident_size: m[1] * page_size(),
        virtual_size: m[0],
    })
}

/// S-023 `os_get_proc_resident_size()`: the resident size in bytes (0 on
/// failure).
pub fn os_get_proc_resident_size() -> u64 {
    os_get_proc_memory_usage().map_or(0, |u| u.resident_size)
}

/// S-023 `os_get_proc_virtual_size()`: the C value — `statm`'s virtual
/// field in PAGES (0 on failure).
pub fn os_get_proc_virtual_size() -> u64 {
    os_get_proc_memory_usage().map_or(0, |u| u.virtual_size)
}

fn sysconf_onln() -> i32 {
    // SAFETY: `_SC_NPROCESSORS_ONLN` returns the online CPU count (> 0 on
    // every supported target); 1 as the never-taken fallback.
    let n = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) };
    if n > 0 { n as i32 } else { 1 }
}

fn cores_internal() -> (i32, i32) {
    let logical = sysconf_onln();
    // The C `/proc/cpuinfo` parse (Linux branch): sum `cpu cores` once per
    // unique `physical id`; 0 -> the logical count (aarch64 `/proc/cpuinfo`
    // has neither field, so physical == logical there, as in C).
    let Ok(text) = std::fs::read_to_string("/proc/cpuinfo") else {
        return (logical, logical);
    };
    let mut physical_id = String::new();
    let mut seen_ids: Vec<String> = Vec::new();
    let mut core_count: i64 = 0;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("physical id") {
            if let Some(v) = rest.split(':').nth(1).and_then(|v| v.split(':').next()) {
                let v = v.trim();
                if !v.is_empty() {
                    physical_id = v.to_string();
                }
            }
        } else if let Some(rest) = line.strip_prefix("cpu cores") {
            let cores: i64 = rest
                .split(':')
                .nth(1)
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(0);
            if cores == 0 {
                continue;
            }
            if seen_ids.is_empty() || !seen_ids.contains(&physical_id) {
                seen_ids.push(physical_id.clone());
                core_count += cores;
            }
        }
    }
    let physical = if core_count == 0 {
        logical
    } else {
        core_count as i32
    };
    (physical, logical)
}

fn cores() -> (i32, i32) {
    use std::sync::OnceLock;
    static CORES: OnceLock<(i32, i32)> = OnceLock::new();
    *CORES.get_or_init(cores_internal)
}

/// S-023 `os_get_physical_cores()` (cached like the C static).
pub fn os_get_physical_cores() -> i32 {
    cores().0
}

/// S-023 `os_get_logical_cores()` (cached like the C static).
pub fn os_get_logical_cores() -> i32 {
    cores().1
}

/// The C `struct os_cpu_usage_info` (platform-nix.c, opaque): the last
/// `times()` samples + the online core count.
#[derive(Debug)]
pub struct CpuUsageInfo {
    last_cpu_time: i64,
    last_sys_time: i64,
    last_user_time: i64,
    core_count: i32,
}

fn tms_sample() -> Option<(i64, i64, i64)> {
    // SAFETY: `sample` is plain C storage filled by `times` on success.
    let mut sample: libc::tms = unsafe { std::mem::zeroed() };
    // SAFETY: `sample` is the zeroed storage above; `times` fills it on
    // success.
    let cpu = unsafe { libc::times(&mut sample) };
    if cpu == -1 {
        None
    } else {
        Some((cpu as i64, sample.tms_stime as i64, sample.tms_utime as i64))
    }
}

/// S-023 `os_cpu_usage_info_start()`: the first sample (C: `bmalloc` +
/// `times` + `sysconf`).
pub fn os_cpu_usage_info_start() -> Option<CpuUsageInfo> {
    let (cpu, sys, user) = tms_sample()?;
    Some(CpuUsageInfo {
        last_cpu_time: cpu,
        last_sys_time: sys,
        last_user_time: user,
        core_count: sysconf_onln(),
    })
}

impl CpuUsageInfo {
    /// S-023 `os_cpu_usage_info_query(info)`: the percent of total CPU
    /// time spent since the last query (0.0 on a non-advancing sample —
    /// the C guards, including the `info == NULL` one, which the bridge
    /// handles).
    pub fn query(&mut self) -> f64 {
        let Some((cpu, sys, user)) = tms_sample() else {
            return 0.0;
        };
        if cpu <= self.last_cpu_time || sys < self.last_sys_time || user < self.last_user_time {
            return 0.0;
        }
        let mut percent = (sys - self.last_sys_time + (user - self.last_user_time)) as f64;
        percent /= (cpu - self.last_cpu_time) as f64;
        percent /= self.core_count as f64;
        self.last_cpu_time = cpu;
        self.last_sys_time = sys;
        self.last_user_time = user;
        percent * 100.0
    }
}

/// S-023 `os_generate_uuid()`: a v4 UUID in the lowercase
/// `uuid_unparse_lower` form (36 chars + NUL — the bridge `bmalloc`s the
/// 37 bytes; this returns the 36).
pub fn os_generate_uuid() -> String {
    let mut b = [0u8; 16];
    // SAFETY: `b` is 16 bytes of writable storage; `getrandom` fills it
    // fully on every supported kernel (the C libuuid falls back to
    // /dev/urandom — same entropy contract for the vector's checks).
    let n = unsafe { libc::getrandom(b.as_mut_ptr().cast(), 16, 0) };
    debug_assert_eq!(n as usize, 16);
    if n as usize != 16 {
        // Never observed; the C reference aborts on a failed RNG read.
        std::process::abort();
    }
    b[6] = (b[6] & 0x0f) | 0x40; // version 4
    b[8] = (b[8] & 0x3f) | 0x80; // variant 1 (RFC 4122)
    let mut s = String::with_capacity(36);
    for (i, byte) in b.iter().enumerate() {
        if matches!(i, 4 | 6 | 8 | 10) {
            s.push('-');
        }
        s.push(char::from_digit((byte >> 4) as u32, 16).unwrap());
        s.push(char::from_digit((byte & 0x0f) as u32, 16).unwrap());
    }
    s
}

/// S-023 `os_is_obs_plugin(path)`: always true on this platform (the C
/// reference ignores the path).
pub fn os_is_obs_plugin(_path: Option<&CStr>) -> bool {
    true
}

/// S-023 `os_get_emulation_status()`: false on Linux (the C reference).
pub fn os_get_emulation_status() -> bool {
    false
}

/// S-023 `os_getcwd(path, size)`: `getcwd` — the buffer pointer the C
/// reference returns (`None` on failure, as C returns NULL).
///
/// # Safety
/// `path` is NULL or C storage of `size` bytes (the C contract).
pub unsafe fn os_getcwd(path: *mut c_char, size: usize) -> Option<*mut c_char> {
    // SAFETY: `path` is C storage of `size` bytes or NULL (the C contract
    // — getcwd(NULL, 0) may allocate, which the reference does not guard;
    // the conformance runner always passes a live buffer).
    let r = unsafe { libc::getcwd(path, size) };
    if r.is_null() { None } else { Some(r) }
}

/// S-023 `os_chdir(path)`: `chdir`'s return (0 on success).
pub fn os_chdir(path: &CStr) -> i32 {
    // SAFETY: `path` is a valid NUL-terminated C string for the call.
    unsafe { libc::chdir(path.as_ptr()) }
}

/// S-023 `os_breakpoint()` / `os_oom()`: `raise(SIGTRAP)` (the C
/// reference).
pub fn os_breakpoint() {
    // SAFETY: `raise` delivers the signal to the calling thread; SIGTRAP
    // is a valid signal number.
    unsafe { libc::raise(libc::SIGTRAP) };
}

#[cfg(test)]
mod tests {
    use super::*;

    // The five syscall/file tests below carry `#[cfg_attr(miri, ignore)]`
    // (the P1-06 CI fix): they exercise the Linux surface the module ports
    // (`getrandom`, `/proc` reads + `sysinfo`, `statvfs` + fs, `times` +
    // `sysconf`, `chdir`/`getcwd`) — none of which Miri's isolation supports
    // (the `open` of `/proc/cpuinfo` aborts the run: "files in `/proc` can
    // bypass the Abstract Machine"). They run in the regular test jobs on
    // Linux; the pure-status test below stays for Miri (the
    // `abi_config.rs` file-system-test precedent).

    #[test]
    #[cfg_attr(miri, ignore)] // getrandom(2) — unsupported under Miri isolation
    fn uuid_v4_format() {
        let u = os_generate_uuid();
        assert_eq!(u.len(), 36);
        assert_eq!(&u[8..9], "-");
        assert_eq!(&u[13..14], "-");
        assert_eq!(&u[18..19], "-");
        assert_eq!(&u[23..24], "-");
        assert_eq!(&u[14..15], "4"); // version
        assert!(matches!(&u[19..20], "8" | "9" | "a" | "b")); // variant
        assert_ne!(u, os_generate_uuid());
        for (i, c) in u.chars().enumerate() {
            if matches!(i, 8 | 13 | 18 | 23) {
                assert_eq!(c, '-');
            } else {
                assert!(c.is_ascii_digit() || ('a'..='f').contains(&c));
            }
        }
    }

    #[test]
    #[cfg_attr(miri, ignore)] // /proc reads + sysinfo — unsupported under Miri isolation
    fn cores_and_memory_positive() {
        assert!(os_get_logical_cores() >= 1);
        assert!(os_get_physical_cores() >= 1);
        assert!(os_get_physical_cores() <= os_get_logical_cores());
        assert!(os_get_sys_total_size() > 0);
        assert!(os_get_sys_free_size() > 0);
        assert!(os_get_sys_free_size() <= os_get_sys_total_size());
        let u = os_get_proc_memory_usage().expect("statm readable");
        assert!(u.resident_size > 0);
        assert!(u.virtual_size > 0);
        assert!(os_get_proc_resident_size() > 0);
        assert!(os_get_proc_virtual_size() > 0);
    }

    #[test]
    #[cfg_attr(miri, ignore)] // file system access + statvfs (Miri isolation)
    fn free_space_dir_ok_missing_err() {
        let d = std::env::temp_dir().join("obs_rust_os_sys_free");
        std::fs::create_dir_all(&d).unwrap();
        let cd = std::ffi::CString::new(d.as_os_str().as_encoded_bytes()).unwrap();
        assert!(os_get_free_space(Some(&cd)) > 0);
        let missing =
            std::ffi::CString::new(d.join("nosuch-dir-xyz").as_os_str().as_encoded_bytes())
                .unwrap();
        assert_eq!(
            os_get_free_space(Some(&missing)),
            -1,
            "missing path -> statvfs error"
        );
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    #[cfg_attr(miri, ignore)] // times()/sysconf — unsupported under Miri isolation
    fn cpu_usage_nonneg_and_null_shape() {
        let mut c = os_cpu_usage_info_start().expect("times() works");
        // Burn a little CPU so the second sample advances.
        let mut x = 0u64;
        for i in 0..2_000_000u32 {
            x = x.wrapping_add(i as u64);
        }
        std::hint::black_box(x);
        let v = c.query();
        assert!(v >= 0.0);
    }

    #[test]
    fn emulation_and_plugin_status() {
        assert!(!os_get_emulation_status());
        assert!(os_is_obs_plugin(None));
    }

    #[test]
    #[cfg_attr(miri, ignore)] // chdir/getcwd — unsupported under Miri isolation
    fn getcwd_roundtrip() {
        let d = std::env::temp_dir();
        let mut buf = [0 as c_char; 4096];
        let orig = std::env::current_dir().unwrap();
        // SAFETY: chdir to a valid dir; restored below.
        unsafe { libc::chdir(d.as_os_str().as_encoded_bytes().as_ptr().cast()) };
        // SAFETY: `buf` is live 4096-byte storage (above).
        let r = unsafe { os_getcwd(buf.as_mut_ptr(), 4096) };
        assert!(r.is_some());
        // SAFETY: restore the original cwd for the test process.
        unsafe { libc::chdir(orig.as_os_str().as_encoded_bytes().as_ptr().cast()) };
    }
}
