# E19S1 (WP-51, P0-16.1): headless smoke host — built against an OBS CMake
# build tree (not the source tree). build.sh drives this:
#
#   cmake -G Ninja -S <this dir> -B <build dir> \
#     -DOBS_BUILD_DIR=<OBS build tree> -DOBS_SRC_DIR=<OBS source tree> \
#     -DOBS_CONFIG=Release -DSIMDE_INCLUDE_DIR=<simde root>
#   cmake --build <build dir>
#
# The executable lands in <OBS_BUILD_DIR>/rundir/<OBS_CONFIG>/bin/ (the rundir
# layout of cmake/linux/helpers.cmake POST_BUILD copies), because libobs
# resolves its .effect data exe-relative (<exe dir>/../share/obs/libobs/,
# libobs/obs-nix.c) and the plugins live at <exe dir>/../lib/obs-modules/core/.

cmake_minimum_required(VERSION 3.28...3.30)

project(obs-headless-smoke C)

if(NOT DEFINED OBS_BUILD_DIR)
  message(FATAL_ERROR "set -DOBS_BUILD_DIR=<OBS build tree>")
endif()
if(NOT DEFINED OBS_SRC_DIR)
  message(FATAL_ERROR "set -DOBS_SRC_DIR=<OBS source tree>")
endif()
if(NOT DEFINED OBS_CONFIG)
  message(FATAL_ERROR "set -DOBS_CONFIG=<build type of the OBS build, e.g. Release>")
endif()
if(NOT DEFINED SIMDE_INCLUDE_DIR)
  message(FATAL_ERROR "set -DSIMDE_INCLUDE_DIR=<simde source root> (obs.h pulls simde headers via util/sse-intrin.h)")
endif()

set(RUNDIR "${OBS_BUILD_DIR}/rundir/${OBS_CONFIG}")

add_executable(obs-headless-smoke main.c)

# libobs public headers (obs.h, obs-scene.h, util/...) from the source tree,
# plus the generated obsconfig.h from the build tree (it is #included by the
# libobs headers; the host itself only uses plain obs.h APIs) and the SIMDe
# include root (obs.h -> graphics/vec4.h -> util/sse-intrin.h -> <simde/...>).
target_include_directories(
  obs-headless-smoke
  PRIVATE "${OBS_SRC_DIR}/libobs"
          "${OBS_BUILD_DIR}/config"
          "${SIMDE_INCLUDE_DIR}"
)

find_package(Threads REQUIRED)

# Link the in-tree linker file; the runtime .so is found through the BUILD_RPATH
# below (the rundir copy, where the POST_BUILD copies put the versioned .so).
target_link_libraries(
  obs-headless-smoke
  PRIVATE "${OBS_BUILD_DIR}/libobs/libobs.so"
          Threads::Threads
)

set_target_properties(
  obs-headless-smoke
  PROPERTIES RUNTIME_OUTPUT_DIRECTORY "${RUNDIR}/bin"
             BUILD_RPATH "${RUNDIR}/lib"
)
