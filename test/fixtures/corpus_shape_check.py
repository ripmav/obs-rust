#!/usr/bin/env python3
"""corpus_shape_check.py — WP-42 bug-fix round (2026-12-02): structural
linter for the SYNTHETIC scene-collection fixtures (test/fixtures/scenes/).

The WP-42 bug audit (10 bugs B1-B10) found that the committed corpus
deviated from the key sets the pinned 33.0.1 frontend actually writes
(`OBSBasic::Save` / `obs_save_source` / `scene_save_item` / the Save*
helpers) — the anonymiser and the JSON load check cannot see any of them.
This linter validates every syn file's key sets (and the value invariants
the audit cites) against those C shapes, all verified against the pinned
checkout (frontend/widgets/OBSBasic_SceneCollections.cpp, libobs/obs.c,
libobs/obs-scene.c, libobs/obs-hotkey.c, plugins/obs-transitions,
frontend/widgets/OBSBasic_Transitions.cpp, frontend/utility/VCamConfig.hpp,
frontend/widgets/OBSProjector.hpp).

Usage:
  corpus_shape_check.py FILE…   validate the given syn files (exit 1 on
                                any problem)
  corpus_shape_check.py --self-test
                                mutate committed corpus files in memory,
                                expect every check to fire (the B1-B10
                                regression tests)

Stdlib only. Public (29-32-era) corpus files are NOT 33.0.1-shape and are
out of scope — pass only syn-*.json.
"""

import json
import math
import os
import sys

# ---------------------------------------------------------------------------
# the C-true key sets (33.0.1)
# ---------------------------------------------------------------------------

# top-level collection, OBSBasic::Save (OBSBasic_SceneCollections.cpp:811-982)
TOP_REQUIRED = frozenset({
    "name", "sources", "groups", "scene_order", "current_scene",
    "current_program_scene", "canvases", "current_transition",
    "transition_duration", "transitions", "quick_transitions",
    "saved_projectors", "preview_locked", "scaling_enabled",
    "scaling_level", "scaling_off_x", "scaling_off_y", "resolution",
    "version",
})
# B1/B2: C saves exactly these six global-audio sources as TOP-LEVEL keys
# (:797-831); there is no "audio" object and no further slots
GLOBAL_AUDIO_SLOTS = frozenset({
    "DesktopAudioDevice1", "DesktopAudioDevice2", "AuxAudioDevice1",
    "AuxAudioDevice2", "AuxAudioDevice3", "AuxAudioDevice4",
})
TOP_OPTIONAL = GLOBAL_AUDIO_SLOTS | frozenset({"virtual-camera", "modules"})

# obs_save_source (obs.c:2443-2520) — the full 33.0.1 source key set;
# canvas_uuid/filters are conditional (written only when present)
SOURCE_KEYS = frozenset({
    "prev_ver", "name", "uuid", "id", "versioned_id", "settings", "mixers",
    "sync", "flags", "volume", "balance", "enabled", "muted", "push-to-mute",
    "push-to-mute-delay", "push-to-talk", "push-to-talk-delay", "hotkeys",
    "deinterlace_mode", "deinterlace_field_order", "monitoring_type",
    "monitoring_enabled", "private_settings",
})
SOURCE_KEYS_OPTIONAL = frozenset({"canvas_uuid", "filters"})

# scene_save_item (obs-scene.c:1324-1339) — written in BOTH coordinate modes
ITEM_KEYS_COMMON = frozenset({
    "name", "source_uuid", "visible", "locked", "rot", "align", "bounds_type",
    "bounds_align", "bounds_crop", "crop_left", "crop_top", "crop_right",
    "crop_bottom", "id", "group_item_backup", "pos", "scale", "bounds",
    "scale_filter", "blend_method", "blend_type", "show_transition",
    "hide_transition", "private_settings",
})
# the relative (version >= 2) branch adds these four (:1336-1349); the
# frontend strip removes exactly these four in absolute mode (:111-135)
ITEM_KEYS_REL = frozenset({"scale_ref", "pos_rel", "scale_rel", "bounds_rel"})

# B6/B7: the seven transition ids registered in 33.0.1 (obs-transitions.c)
TRANSITION_IDS = frozenset({
    "cut_transition", "fade_transition", "swipe_transition",
    "slide_transition", "obs_stinger_transition", "fade_to_color_transition",
    "wipe_transition",
})

# Per-source-type settings keys 33.0.1 knows (R1: the slideshow drift was
# invisible to the source-keyset check). A source's settings keys must be a
# subset of the known set; REQUIRED must be present. 33.0.1 slideshow mk2
# (obs-slideshow-mk2.c S_* constants).
SOURCE_SETTINGS_KEYS = {
    "slideshow": frozenset({
        "files", "transition", "slide_time", "transition_speed",
        "use_custom_size", "playback_behavior", "slide_mode",
        "playback_mode", "randomize", "loop", "hide",
    }),
}
SOURCE_SETTINGS_REQUIRED = {
    "slideshow": frozenset({"files"}),
}
# their 33.0.1 settings keys (the S_* defines per plugin file); cut/fade have
# none (non-configurable — their saved settings object is JSON null)
TRANSITION_SETTINGS_KEYS = {
    "cut_transition": frozenset(),
    "fade_transition": frozenset(),
    "fade_to_color_transition": frozenset({"color", "switch_point"}),
    "swipe_transition": frozenset({"direction", "swipe_in"}),
    "slide_transition": frozenset({"direction"}),
    "wipe_transition": frozenset({"luma_image", "luma_invert",
                                  "luma_softness"}),
    "obs_stinger_transition": frozenset({
        "path", "hw_decode", "preload", "transition_point", "tp_type",
        "track_matte_enabled", "track_matte_layout", "invert_matte",
        "track_matte_path", "enable_monitoring", "audio_fade_style",
    }),
}

# B4: ProjectorType (OBSProjector.hpp:7-13)
PROJECTOR_KEYS = frozenset({"name", "monitor", "type", "geometry",
                            "alwaysOnTop", "alwaysOnTopOverridden"})
PROJECTOR_TYPES = range(0, 5)

# B5: VCamOutputType (VCamConfig.hpp:5-11)
VCAM_KEYS = frozenset({"type2", "type", "internal", "scene", "source"})
VCAM_TYPES = range(0, 5)

# B9: 33.0.1 audio-input registration (see generate_corpus.py
# AUDIO_INPUT_IDS, verified per id against the pinned tree's
# source_info.output_flags)
AUDIO_INPUT_IDS = {
    "wasapi_input_capture", "wasapi_output_capture",
    "wasapi_process_output_capture", "coreaudio_input_capture",
    "coreaudio_output_capture", "sck_audio_capture", "pulse_input_capture",
    "pulse_output_capture", "alsa_input_capture", "jack_output_capture",
    "oss_input_capture", "sndio_output_capture", "dshow_input",
    "ffmpeg_source", "decklink-input", "aja_source", "game_capture",
    "window_capture", "vlc_source", "macos-avcapture",
    "macos-avcapture-fast",
}
LIBOBS_AUDIO_HOTKEYS = ("libobs.mute", "libobs.unmute", "libobs.monitor-on",
                        "libobs.monitor-off", "libobs.push-to-mute",
                        "libobs.push-to-talk")
MEDIA_HOTKEYS = ("MediaSource.Restart", "MediaSource.Stop")

DEFAULT_RESOLUTION = (1920, 1080)


def _nudge(v):
    """nudge_abs_values (obs-scene.c:360-363)."""
    return math.floor(v * 2.0 + 0.5) / 2.0


def _collection_resolution(doc):
    res = doc.get("resolution")
    if isinstance(res, dict):
        return float(res.get("x", 0)), float(res.get("y", 0))
    return DEFAULT_RESOLUTION


def expected_hotkeys(src):
    """B9: the hotkey names C writes for a source, in registration order."""
    sid = src.get("id")
    if sid == "scene":
        names = ["OBSBasic.SelectScene"]
        for it in src.get("settings", {}).get("items", []):
            if not it.get("group_item_backup"):
                names += [f"libobs.show_scene_item.{it.get('id')}",
                          f"libobs.hide_scene_item.{it.get('id')}"]
        return names
    if sid == "group":
        names = []
        for it in src.get("settings", {}).get("items", []):
            names += [f"libobs.show_scene_item.{it.get('id')}",
                      f"libobs.hide_scene_item.{it.get('id')}"]
        return names
    if sid in AUDIO_INPUT_IDS:
        names = list(LIBOBS_AUDIO_HOTKEYS)
        if sid == "ffmpeg_source":
            names.extend(MEDIA_HOTKEYS)
        return names
    return []


def check_source(src, label, problems):
    if not isinstance(src, dict):
        problems.append(f"{label}: not an object")
        return
    keys = set(src)
    if not (SOURCE_KEYS <= keys <= SOURCE_KEYS | SOURCE_KEYS_OPTIONAL):
        missing = SOURCE_KEYS - keys
        extra = keys - (SOURCE_KEYS | SOURCE_KEYS_OPTIONAL)
        problems.append(
            f"{label}: source key set differs from 33.0.1 obs_save_source "
            f"(missing {sorted(missing) or '-'}, extra {sorted(extra) or '-'})")
    hk = src.get("hotkeys")
    if not isinstance(hk, dict):
        problems.append(f"{label}: hotkeys is not an object")
        return
    exp = expected_hotkeys(src)
    if list(hk.keys()) != exp:
        problems.append(f"{label} ({src.get('id')} {src.get('name')!r}): "
                        f"hotkeys {list(hk.keys())} != 33.0.1 registration "
                        f"{exp}")
    for name, bindings in hk.items():
        if not isinstance(bindings, list):
            problems.append(f"{label}: hotkey {name!r} bindings not an array")
    st = src.get("settings")
    known = SOURCE_SETTINGS_KEYS.get(src.get("id"))
    if known is not None and isinstance(st, dict):
        keys = set(st)
        extra = keys - known
        missing = SOURCE_SETTINGS_REQUIRED[src["id"]] - keys
        if extra or missing:
            problems.append(
                f"{label}: {src.get('id')} settings keys differ from the "
                f"33.0.1 plugin's (missing {sorted(missing) or '-'}"
                f", unknown {sorted(extra) or '-'})")


def check_item_transition(sh, label, problems):
    if not isinstance(sh, dict):
        problems.append(f"{label}: show/hide transition not an object")
        return
    if not sh.get("id"):
        return  # no override: only "duration" (C, obs-scene.c:4115-4131)
    if set(sh) != {"id", "versioned_id", "name", "transition", "duration"}:
        problems.append(f"{label}: show/hide transition keys {sorted(sh)} "
                        "!= {id, versioned_id, name, transition, duration}")
    elif sh["id"] not in TRANSITION_IDS:
        problems.append(f"{label}: unregistered transition id "
                        f"{sh['id']!r} (33.0.1 registers only {sorted(TRANSITION_IDS)})")


def check_items(items, dims, in_group, label, problems, version):
    for it in items:
        ilabel = f"{label} item {it.get('name')!r}"
        rel = version >= 2
        want = ITEM_KEYS_COMMON | (ITEM_KEYS_REL if rel else frozenset())
        keys = set(it)
        if keys != want:
            problems.append(
                f"{ilabel}: item key set differs from scene_save_item "
                f"missing {sorted(want - keys) or '-'}, "
                f"extra {sorted(keys - want) or '-'}")
        # B6: show/hide transition ids
        check_item_transition(it.get("show_transition"),
                              f"{ilabel} show_transition", problems)
        check_item_transition(it.get("hide_transition"),
                              f"{ilabel} hide_transition", problems)
        # B10: the written pos must be the absolute conversion of pos_rel
        if rel and isinstance(it.get("pos"), dict) and \
                isinstance(it.get("pos_rel"), dict):
            w, h = dims
            p, r = it["pos"], it["pos_rel"]
            ax = r["x"] * h / 2.0 + w / 2.0
            ay = r["y"] * h / 2.0 + h / 2.0
            if not in_group:
                ax, ay = _nudge(ax), _nudge(ay)
                if p["x"] * 2 != round(p["x"] * 2) or \
                        p["y"] * 2 != round(p["y"] * 2):
                    problems.append(f"{ilabel}: pos {p} not on the .5 grid "
                                    "(C nudges non-group scene items)")
            if abs(p["x"] - ax) > 1e-6 or abs(p["y"] - ay) > 1e-6:
                problems.append(f"{ilabel}: pos {p} is not the "
                                f"pos_to_absolute conversion of pos_rel "
                                f"{r} (= {ax}, {ay}) — B10 inconsistency")


def check_doc(doc):
    """Return the list of problems (empty = the file is 33.0.1 C-shape)."""
    problems = []

    # B1/B2: top level
    if "audio" in doc:
        problems.append("top-level 'audio' object — 33.0.1 saves the global "
                        "audio sources as top-level keys, never an object")
    unknown = set(doc) - (TOP_REQUIRED | TOP_OPTIONAL)
    if unknown:
        problems.append(f"unknown top-level keys {sorted(unknown)}")
    missing = TOP_REQUIRED - set(doc)
    if missing:
        problems.append(f"missing top-level keys {sorted(missing)}")

    version = doc.get("version", 0)
    # B8: migration_resolution is written only in relative mode (version 2)
    if version < 2 and "migration_resolution" in doc:
        problems.append("migration_resolution with version < 2 — C writes it "
                        "only in relative mode (and reads it only at >= 2)")
    res = _collection_resolution(doc)

    for slot, val in doc.items():
        if slot in GLOBAL_AUDIO_SLOTS:
            check_source(val, f"global audio {slot!r}", problems)

    # B3: sources / groups arrays
    sources = doc.get("sources", [])
    groups = doc.get("groups", [])
    src_uuids = [s.get("uuid") for s in sources if isinstance(s, dict)]
    if len(src_uuids) != len(set(src_uuids)):
        problems.append("duplicate uuid inside the sources array")
    dup = set(src_uuids) & {g.get("uuid") for g in groups
                            if isinstance(g, dict)}
    if dup:
        problems.append(f"uuid(s) {sorted(dup)} in BOTH sources and groups — "
                        "C load merges groups into sources and would "
                        "instantiate them twice")
    for s in sources:
        check_source(s, f"sources[{s.get('name')!r}]", problems)
        if s.get("id") == "group":
            problems.append(f"sources[{s.get('name')!r}]: group in the "
                            "sources array — C saves groups in 'groups' only")
    for g in groups:
        check_source(g, f"groups[{g.get('name')!r}]", problems)
        if g.get("id") == "scene":
            problems.append(f"groups[{g.get('name')!r}]: scene in the groups "
                            "array — C saves scenes in 'sources'")

    # scene / group items (B8 item key sets, B10 pos/pos_rel)
    for s in sources + groups:
        if not isinstance(s, dict) or s.get("id") not in ("scene", "group"):
            continue
        st = s.get("settings", {})
        if s["id"] == "scene" and st.get("custom_size"):
            dims = (float(st.get("cx", 0)), float(st.get("cy", 0)))
        else:
            dims = res
        check_items(st.get("items", []), dims,
                    in_group=(s["id"] == "group"),
                    label=f"{s['id']} {s.get('name')!r}", problems=problems,
                    version=version)

    # B7: top-level transitions
    for i, t in enumerate(doc.get("transitions", [])):
        if set(t) != {"name", "id", "settings"}:
            problems.append(f"transitions[{i}]: keys {sorted(t)} != "
                            "{name, id, settings} (C's SaveTransitions writes "
                            "only those — the pre-22 transition_* keys are gone)")
        tid = t.get("id")
        if tid not in TRANSITION_IDS:
            problems.append(f"transitions[{i}]: unregistered transition id "
                            f"{tid!r}")
        else:
            st = t.get("settings")
            if st is not None and not isinstance(st, dict):
                problems.append(f"transitions[{i}] {tid}: settings not an "
                                "object (or null for cut/fade)")
            elif isinstance(st, dict) and \
                    not set(st) <= TRANSITION_SETTINGS_KEYS[tid]:
                problems.append(f"transitions[{i}] {tid}: unknown 33.0.1 "
                                f"settings keys "
                                f"{sorted(set(st) - TRANSITION_SETTINGS_KEYS[tid])}")

    # B4: saved projectors
    for i, p in enumerate(doc.get("saved_projectors", [])):
        unknown = set(p) - PROJECTOR_KEYS
        if unknown:
            problems.append(f"saved_projectors[{i}]: unknown keys "
                            f"{sorted(unknown)}")
        t = p.get("type")
        if not isinstance(t, int) or t not in PROJECTOR_TYPES:
            problems.append(f"saved_projectors[{i}]: type {t!r} not a "
                            "ProjectorType (0=Source … 4=Multiview)")
        elif t in (0, 1) and "name" not in p:
            problems.append(f"saved_projectors[{i}]: type {t} (Source/Scene) "
                            "without a name — C always saves the name for "
                            "those")

    # B5: virtual camera
    vc = doc.get("virtual-camera")
    if vc is not None:
        unknown = set(vc) - VCAM_KEYS
        if unknown:
            problems.append(f"virtual-camera: unknown keys {sorted(unknown)}")
        t2 = vc.get("type2")
        if not isinstance(t2, int) or t2 not in VCAM_TYPES:
            problems.append(f"virtual-camera: type2 {t2!r} not a "
                            "VCamOutputType (0..4)")
        if "scene" in vc and t2 != 1:
            problems.append("virtual-camera: 'scene' key only for "
                            "SceneOutput (type2=1)")
        if "source" in vc and t2 != 2:
            problems.append("virtual-camera: 'source' key only for "
                            "SourceOutput (type2=2)")

    return problems


def check_file(path):
    with open(path, encoding="utf-8") as f:
        doc = json.load(f)
    return check_doc(doc)


def self_test():
    """B1-B10 regression tests: mutate committed corpus files in memory and
    expect the matching check to fire (and the pristine files to pass)."""
    here = os.path.dirname(os.path.abspath(__file__))

    def load(name):
        with open(os.path.join(here, "scenes", name), encoding="utf-8") as f:
            return json.load(f)

    def mut_audio(doc):  # B1
        doc["audio"] = {"DesktopAudioDevice1": doc["sources"][1]}

    def mut_audio_slot(doc):  # B2
        doc["DesktopAudioDevice3"] = dict(doc["DesktopAudioDevice1"])

    def mut_group_dup(doc):  # B3
        doc["sources"].append(doc["groups"][0])

    def mut_projector(doc):  # B4
        doc["saved_projectors"][0]["type"] = 7

    def mut_vcam(doc):  # B5
        doc["virtual-camera"] = {"type2": 3, "scene": "Studio"}

    def _items(doc):
        for s in doc["sources"]:
            if s["id"] == "scene":
                return s["settings"]["items"]
        return []

    def mut_item_transition(doc):  # B6
        it = [i for i in _items(doc) if i["show_transition"].get("id")][0]
        it["show_transition"]["id"] = "fade"

    def mut_transition(doc):  # B7
        t = [t for t in doc["transitions"] if t["id"] == "fade_transition"][0]
        t["settings"] = {"duration": 300}
        doc["transitions"][0]["transition_source_a"] = "x"

    def mut_v1(doc):  # B8
        doc["migration_resolution"] = {"x": 1920, "y": 1080}

    def mut_v1_item(doc):  # B8
        del _items(doc)[0]["bounds_crop"]

    def mut_hotkeys(doc):  # B9
        scene = [s for s in doc["sources"] if s["id"] == "scene"][0]
        del scene["hotkeys"]["OBSBasic.SelectScene"]

    def mut_pos(doc):  # B10
        it = [i for i in _items(doc) if i["name"] == "Window"][0]
        it["pos_rel"] = {"x": 0.0, "y": 0.0}

    def mut_slideshow(doc):  # R1
        s = [s for s in doc["sources"] if s["id"] == "slideshow"][0]
        s["settings"]["images"] = s["settings"].pop("files")

    cases = [
        ("syn-groups-items.json", mut_audio, "top-level 'audio'"),
        ("syn-audio-devices.json", mut_audio_slot, "DesktopAudioDevice3"),
        ("syn-groups-items.json", mut_group_dup, "BOTH sources and groups"),
        ("syn-projectors-vcam.json", mut_projector, "ProjectorType"),
        ("syn-projectors-vcam.json", mut_vcam, "SceneOutput"),
        ("syn-item-transforms.json", mut_item_transition,
         "unregistered transition id"),
        ("syn-transitions-all.json", mut_transition, "{name, id, settings}"),
        ("syn-v1-absolute.json", mut_v1, "migration_resolution"),
        ("syn-v1-absolute.json", mut_v1_item, "bounds_crop"),
        ("syn-browser-basic.json", mut_hotkeys, "hotkeys"),
        ("syn-game-capture.json", mut_pos, "pos_to_absolute"),
        ("syn-image-text-color.json", mut_slideshow, "slideshow settings keys"),
    ]
    for name, mut, expect in cases:
        doc = load(name)
        mut(doc)
        problems = check_doc(doc)
        if not any(expect in p for p in problems):
            raise AssertionError(
                f"self-test FAILED: {name} mutation not caught — expected a "
                f"problem containing {expect!r}, got {problems}")
    for name in {c[0] for c in cases}:
        problems = check_doc(load(name))
        if problems:
            raise AssertionError(
                f"self-test FAILED: pristine {name} has problems: {problems}")
    print(f"self-test: OK ({len(cases)} mutations caught, "
          f"{len({c[0] for c in cases})} pristine files clean)")
    return 0


def main(argv):
    if argv and argv[0] == "--self-test":
        return self_test()
    if not argv:
        print(__doc__, file=sys.stderr)
        return 2
    bad = 0
    for path in argv:
        problems = check_file(path)
        if problems:
            bad += 1
            for p in problems:
                print(f"{path}: {p}", file=sys.stderr)
        else:
            print(f"{path}: ok")
    if bad:
        print(f"shape check: {bad} file(s) with problems", file=sys.stderr)
        return 1
    print(f"shape check: {len(argv)} file(s) ok")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
