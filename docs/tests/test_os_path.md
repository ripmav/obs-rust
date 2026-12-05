# Test matrix: cmocka os-path extension (test/cmocka)

- Test file: `test/cmocka/test_os_path.c` (cmocka, CMake `obs-cmocka` project, links `OBS::libobs`)
- Task: P0-14.1 (kept from the C reference; retired with the C harness at P7-25)
- Golden files: none

Byte-identical to the pinned 33.0.1 C reference `test/cmocka/test_os_path.c`
(kept per the P0-14.1 "kept, extended, then retired" rule). The single cmocka
test `os_get_path_extension_test` loops the table below over
`os_get_path_extension` (`libobs/util/platform.h`).

| Case                     | Input (C string literal, verbatim)        | Expected              | Platforms             | Status                                           |
| ------------------------ | ----------------------------------------- | --------------------- | --------------------- | ------------------------------------------------ |
| ext_posix                | `"/home/user/a.txt"`                      | `".txt"`              | Linux, Windows, macOS | skip(OBS ctest harness only, not this repo's CI) |
| ext_win                  | `"C:\\Users\\user\\Documents\\video.mp4"` | `".mp4"`              | Linux, Windows, macOS | skip(OBS ctest harness only, not this repo's CI) |
| ext_dot_slash_back       | `"./\\"`                                  | `NULL` (no extension) | Linux, Windows, macOS | skip(OBS ctest harness only, not this repo's CI) |
| ext_back_slash_slash     | `".\\/"`                                  | `NULL` (no extension) | Linux, Windows, macOS | skip(OBS ctest harness only, not this repo's CI) |
| ext_slash_dot_back       | `"/.\\"`                                  | `NULL` (no extension) | Linux, Windows, macOS | skip(OBS ctest harness only, not this repo's CI) |
| ext_slash_back_dot       | `"/\\."`                                  | `"."` (dot only)      | Linux, Windows, macOS | skip(OBS ctest harness only, not this repo's CI) |
| ext_back_slash_slash_dot | `"\\/."`                                  | `"."` (dot only)      | Linux, Windows, macOS | skip(OBS ctest harness only, not this repo's CI) |
| ext_back_dot_slash       | `"\\./"`                                  | `NULL` (no extension) | Linux, Windows, macOS | skip(OBS ctest harness only, not this repo's CI) |
| ext_empty                | `""`                                      | `NULL` (no extension) | Linux, Windows, macOS | skip(OBS ctest harness only, not this repo's CI) |

Notes: runs only in the OBS Studio ctest harness — a full OBS configure needs
GL/glib/ffmpeg that this repo's CI does not install (documented scope cut,
WP-39/40/41 precedent); the vectors are C-reference behaviour and the file is
kept unchanged until P7-25 retires the C harness.
