//! S-023-R82: `os_get_executable_path_ptr` (Linux: `/proc/self/exe`,
//! Windows: `GetModuleFileNameW` — WP-38 / finding 5).
//!
//! The macOS sysctl / FreeBSD paths are not ported (the nix reference in
//! `platform-nix.c` has them; the Linux `/proc/self/exe` branch is the
//! one the conformance vectors pin).

#[cfg(unix)]
use std::ffi::CString;
#[cfg(unix)]
use std::path::PathBuf;

/// The directory of the running executable, or that directory + `name`
/// appended when `name` is Some and non-empty (S-023-R82). `None` if the
/// executable path cannot be determined.
///
/// Windows (the C `strrchr` algorithm, platform-windows.c): the
/// directory keeps its trailing slash, and a relative exe path (no
/// slash) is kept as-is, so a non-empty `name` is concatenated WITHOUT
/// a separator (`"bar.exe" + "obs"` = `"bar.exeobs"` — the C quirk,
/// WP-38 bug audit B2).
pub fn os_get_executable_path_ptr(name: Option<&str>) -> Option<String> {
    #[cfg(windows)]
    {
        // C reference (platform-windows.c): `GetModuleFileNameW(NULL,
        // MAX_PATH)` — the main module — then backslashes to forward
        // slashes, and the C string logic (WP-38 bug audit B2) below.
        use crate::winapi;
        let mut buf = [0u16; winapi::MAX_PATH as usize];
        // SAFETY: `buf` holds MAX_PATH wchars; NULL is the main module;
        // the return is the character count incl. NUL (0 on failure).
        let n = unsafe {
            winapi::GetModuleFileNameW(std::ptr::null_mut(), buf.as_mut_ptr(), winapi::MAX_PATH)
        };
        if n == 0 {
            return None;
        }
        // SAFETY: `buf[..n-1]` holds the path without the NUL terminator
        // (the C `os_wcs_to_utf8_ptr` uses `wcslen`, which stops at it).
        let path = String::from_utf16_lossy(&buf[..n as usize - 1]).replace('\\', "/");
        Some(exe_dir_with_name(&path, name))
    }
    #[cfg(unix)]
    {
        // SAFETY: a valid NUL-terminated path, buffer large enough.
        let c = CString::new("/proc/self/exe").ok()?;
        let mut buf = [0u8; 4096];
        // readlink(2) takes a c_char buffer (*mut i8 on x86_64, *mut u8 on
        // aarch64); .cast() infers the platform type.
        // SAFETY: `buf` is valid for len bytes (allocated above); `c` is a NUL-terminated path.
        let n = unsafe { libc::readlink(c.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
        if n <= 0 {
            return None;
        }
        // The readlink result is lossy-mangled for invalid UTF-8
        // (U+FFFD) — the documented deviation of the exe-path bridge
        // (kernel exe paths are overwhelmingly UTF-8).
        let path = PathBuf::from(String::from_utf8_lossy(&buf[..n as usize]).into_owned());
        let dir = path.parent()?.to_path_buf();
        match name {
            // C (platform-nix.c): `dstr_cat(&path, "/")` runs BEFORE the
            // name check — the result ALWAYS ends with `/` when the name
            // is NULL/empty (vector 33 pins suffix=1 for both).
            Some(n) if !n.is_empty() => Some(format!("{}/{}", dir.display(), n)),
            _ => Some(format!("{}/", dir.display())),
        }
    }
}

/// The C `os_get_executable_path_ptr` string logic (platform-windows.c
/// `strrchr`/`dstr_resize`/`dstr_cat`, WP-38 bug audit B2): the
/// directory is the path up to and INCLUDING the last `/`; a path
/// without a slash (a relative exe name — `GetModuleFileNameW` returns
/// e.g. `"bar.exe"` or `"..\\foo.exe"` when the exe was launched
/// relatively) has no directory and is kept as-is; then `name` is
/// appended verbatim when non-empty — C's `dstr_cat` adds no separator
/// (`"bar.exe" + "obs"` = `"bar.exeobs"`).
#[cfg(any(windows, test))]
fn exe_dir_with_name(path: &str, name: Option<&str>) -> String {
    let mut dir = match path.rfind('/') {
        Some(i) => path[..=i].to_string(),
        None => path.to_string(),
    };
    if let Some(n) = name.filter(|n| !n.is_empty()) {
        dir.push_str(n);
    }
    dir
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(all(target_os = "linux", not(miri)))]
    fn executable_path() {
        // R82 Linux variant (/proc/self/exe): not present on macOS/Windows
        // — the per-OS variants arrive with the S-023 platform crate.
        // The directory of the running executable (C always appends the
        // separator — vector 33's suffix check).
        let dir = os_get_executable_path_ptr(None).expect("exe dir");
        let cur = std::env::current_exe().expect("current exe");
        assert_eq!(
            Some(dir.clone()),
            cur.parent().map(|p| format!("{}/", p.to_string_lossy()))
        );

        // + "/" + name when non-empty
        let with_name = os_get_executable_path_ptr(Some("obs")).expect("exe dir + name");
        assert_eq!(with_name, format!("{dir}obs"));

        // an empty name behaves like None (the trailing `/` stays — C's
        // dstr_cat("/") runs before the name check)
        let empty = os_get_executable_path_ptr(Some("")).expect("exe dir");
        assert_eq!(empty, dir);
    }

    // The C string logic (WP-38 bug audit B2) as pure logic — runs on
    // every host. The audit reproduced the C outputs for a relative exe
    // path (no drive root): `GetModuleFileNameW` then returns
    // `"bar.exe"` or `"..\\foo.exe"` (the latter already
    // backslash->slash-converted, as the caller does, as in C).
    #[test]
    fn exe_dir_with_name_bare_name() {
        // no slash: no directory extraction (C keeps the buffer as-is);
        // the name is concatenated WITHOUT a separator (C dstr_cat)
        assert_eq!(exe_dir_with_name("bar.exe", None), "bar.exe");
        assert_eq!(exe_dir_with_name("bar.exe", Some("obs")), "bar.exeobs");
        assert_eq!(exe_dir_with_name("bar.exe", Some("")), "bar.exe");
    }

    #[test]
    fn exe_dir_with_name_with_slash() {
        // the directory is up to and including the last slash (C keeps
        // the trailing slash)
        assert_eq!(exe_dir_with_name("../foo.exe", None), "../");
        assert_eq!(exe_dir_with_name("../foo.exe", Some("obs")), "../obs");
        assert_eq!(exe_dir_with_name("../foo.exe", Some("")), "../");
        // the drive root `"C:\\"` -> `"C:/"`
        assert_eq!(exe_dir_with_name("C:/", None), "C:/");
        assert_eq!(exe_dir_with_name("C:/", Some("obs")), "C:/obs");
        // the normal absolute form
        assert_eq!(exe_dir_with_name("C:/foo/bar.exe", None), "C:/foo/");
        assert_eq!(
            exe_dir_with_name("C:/foo/bar.exe", Some("obs")),
            "C:/foo/obs"
        );
    }

    #[test]
    #[cfg(windows)]
    #[cfg_attr(miri, ignore)]
    fn executable_path_windows() {
        // R82 Windows variant (GetModuleFileNameW): the directory of the
        // running executable (forward slashes, as in the C reference's
        // dstr_replace("\\", "/")), INCLUDING the trailing slash (the C
        // `strrchr` resize keeps it — WP-38 bug audit B2).
        let dir = os_get_executable_path_ptr(None).expect("exe dir");
        let cur = std::env::current_exe().expect("current exe");
        let cur_s = cur.to_string_lossy().replace('\\', "/");
        // the C algorithm applied to the actual exe path (a relative
        // exe path has no slash — kept as-is, then the name is
        // concatenated separator-less)
        let want = match cur_s.rfind('/') {
            Some(i) => cur_s[..=i].to_string(),
            None => cur_s,
        };
        assert_eq!(dir, want, "exe dir");

        // + name when non-empty — concatenated onto the dir (which
        // carries the trailing slash when there is one)
        let with_name = os_get_executable_path_ptr(Some("obs")).expect("exe dir + name");
        assert_eq!(with_name, format!("{want}obs"));

        // an empty name behaves like None
        let empty = os_get_executable_path_ptr(Some("")).expect("exe dir");
        assert_eq!(empty, dir);
    }
}
