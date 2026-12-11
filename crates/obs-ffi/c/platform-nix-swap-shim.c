/*
 * P1-06.2/.3 conformance shim (platform area, swap mode only): the C
 * names of the eleven platform-nix.c exports the obs-ffi staticlib
 * carries under `obs_ffi_platnix_*` symbol names (the codegen-unit
 * collision contract — see the abi_platform_nix.rs module docs). This
 * shim is the platform/ swap build's provider for all of them
 * (mkdir/rmdir/unlink/rename/copyfile/sleepto-fast/breakpoint/oom/
 * dlopen/dlsym/dlclose); it is NOT linked anywhere else (the other
 * areas keep their own models — the helpers VFS fakes, the avio sleep
 * model, the stub stand-ins).
 *
 * Built only via test/conformance/run.sh (the per-area shim precedent:
 * dstr-variadic-bridge.c, srcprof-bridge.c).
 */
#include <stdbool.h>
#include <stdint.h>

/* The Rust exports (abi_platform_nix.rs). */
extern int obs_ffi_platnix_mkdir(const char *path);
extern int obs_ffi_platnix_rmdir(const char *path);
extern int obs_ffi_platnix_unlink(const char *path);
extern int obs_ffi_platnix_rename(const char *old_path, const char *new_path);
extern int obs_ffi_platnix_copyfile(const char *file_in, const char *file_out);
extern bool obs_ffi_platnix_sleepto_ns_fast(uint64_t time_target);
extern void *obs_ffi_platnix_dlopen(const char *path);
extern void *obs_ffi_platnix_dlsym(void *module, const char *func);
extern void obs_ffi_platnix_dlclose(void *module);
extern void obs_ffi_platnix_breakpoint(void);
extern void obs_ffi_platnix_oom(void);

int os_mkdir(const char *path)
{
	return obs_ffi_platnix_mkdir(path);
}

int os_rmdir(const char *path)
{
	return obs_ffi_platnix_rmdir(path);
}

int os_unlink(const char *path)
{
	return obs_ffi_platnix_unlink(path);
}

int os_rename(const char *old_path, const char *new_path)
{
	return obs_ffi_platnix_rename(old_path, new_path);
}

int os_copyfile(const char *file_in, const char *file_out)
{
	return obs_ffi_platnix_copyfile(file_in, file_out);
}

bool os_sleepto_ns_fast(uint64_t time_target)
{
	return obs_ffi_platnix_sleepto_ns_fast(time_target);
}
void *os_dlopen(const char *path)
{
	return obs_ffi_platnix_dlopen(path);
}

void *os_dlsym(void *module, const char *func)
{
	return obs_ffi_platnix_dlsym(module, func);
}

void os_dlclose(void *module)
{
	obs_ffi_platnix_dlclose(module);
}

/* P1-06.2/.3 bug-fix round (LOW-1): no platform vector calls these
 * today, but without these wrappers a future one would fail to link in
 * swap mode while check mode passes (check links platform-nix.c,
 * which defines the C names). */
void os_breakpoint(void)
{
	obs_ffi_platnix_breakpoint();
}

void os_oom(void)
{
	obs_ffi_platnix_oom();
}
