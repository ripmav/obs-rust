# S-067 Preview canvas interaction: selection, handles, drag, stretch, crop, rotate, snapping

|              |                                                                                                                                                                                                                                                                                                                                                                                             |
| ------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Status       | Draft (E21S4, 2026-11-28) — resolves S-069's deferred "preview interaction" reference                                                                                                                                                                                                                                                                                                       |
| Spec version | initial                                                                                                                                                                                                                                                                                                                                                                                     |
| Reference    | OBS Studio 33.0.1: `frontend/widgets/OBSBasicPreview.cpp` (2912) + `.hpp` (215), `frontend/widgets/OBSBasic_SceneItems.cpp` (1433)                                                                                                                                                                                                                                                          |
| Target crate | the frontend preview crate (P6-07.2 uses this spec; P6-07.9 unit-tests the pure geometry)                                                                                                                                                                                                                                                                                                   |
| Depends on   | S-069 (the `OBSBasicPreview` widget surface, scaling state + signals, host window, `GetSelectionColor`/`GetCropColor`/`GetHoverColor`), S-033 (scene/sceneitem transform API: `obs_sceneitem_get_box_transform`, `get_draw_transform`, `defer_group_resize_*`, `defer_update_*`, `get_info2`/`set_info2`, `set_crop`, alignment), S-008 (vec2/vec3/matrix4), S-009 (`RAD`/`DEG`, `EPSILON`) |
| Conformance  | none drivable by the conformance runner (Qt mouse input); the pure geometry (R03, R05, R13, R19, R23, R26, the snap-offset helpers) gets Rust unit tests per P6-07.9                                                                                                                                                                                                                        |

## 1. Scope

Everything the preview canvas does with input and shows in response: mouse/keyboard/wheel events,
hit-testing, handle finding, selection (click / Ctrl-click / box), move/stretch/crop/rotate,
snapping (screen, center, item-to-item), cursors, the selection-box/overflow/spacing rendering,
scrolling, and the scene-item transform actions (rotate 90/180, flip, fit/stretch to screen,
centering, remove) from `OBSBasic_SceneItems.cpp`.

Out of scope: the preview widget surface, scaling state machine and signals (S-069 R07/R10 — this
spec *uses* them: `scalingLevel`/`scalingAmount`/`fixedScaling`/`scrollingOffset`, `DisplayResized`),
the host `OBSBasic_Preview` chrome (S-069), the undo/redo stack itself (S-048 area — only the
transform actions' names and payloads are pinned here), the scene item API internals (S-033).

This spec is written so the geometry is implementable and testable without Qt: every rule states its
inputs/outputs in scene coordinates (OBS output px) unless marked UI-space.

## 2. Constants and state

- **S-067-R00** Constants (normative): `HANDLE_RADIUS = 4.0` (UI px), `HANDLE_SEL_RADIUS = 6.0`
  (UI px), `MAX_SCALING_LEVEL = 32`, `MAX_SCALING_AMOUNT = 8.0`, `ZOOM_SENSITIVITY = 8^(1/32)`
  (S-069 R07), `SPACER_LABEL_MARGIN = 6.0` (UI px), `HELPER_ROT_BREAKPOINT = 45.0°`. Handle flags:
  `ITEM_LEFT 1 / ITEM_RIGHT 2 / ITEM_TOP 4 / ITEM_BOTTOM 8 / ITEM_ROT 16`; handle positions:
  TopLeft `TOP|LEFT`, TopCenter `TOP`, TopRight `TOP|RIGHT`, CenterLeft `LEFT`, CenterRight `RIGHT`,
  BottomLeft `BOTTOM|LEFT`, BottomCenter `BOTTOM`, BottomRight `BOTTOM|RIGHT`, Rot `ROT`.
- **S-067-R01** Interaction state of the widget (one instance; UI-thread-owned except where noted):
  `startCrop` (crop at drag start), `startItemPos`, `cropSize` (source size minus crop),
  `stretchGroup`/`stretchItem` (OBSSceneItem), `stretchHandle`, `rotateAngle` (item rot at drag
  start, degrees), `rotatePoint` (rotation pivot in scene px), `offsetPoint` (item pos minus pivot,
  rotated by -itemRot), `stretchItemSize` (item size in scene px, R05), `screenToItem`/`itemToScreen`
  (matrices, R06), `invGroupTransform` (inverse group draw transform), `startPos`/`mousePos`
  (scene px, rounded while dragging), `lastMoveOffset`, `scrollingFrom`/`scrollingOffset` (UI px),
  `mouseDown`/`mouseMoved`/`mouseOverItems`/`cropping`/`locked`/`scrollMode`/`fixedScaling`/
  `selectionBox`, `overflowHidden`/`overflowSelectionHidden`/`overflowAlwaysVisible`,
  `scalingLevel`/`scalingAmount`/`groupRot`, `snapGuides` (vector of `SnapGuide{start,end}` in
  scene px, drawn by R27), `hoveredPreviewItems`/`selectedItems` (vectors, guarded by `selectMutex`,
  shared with the render thread), `wrapper` (saved transform state at press, for undo).

## 3. Coordinate mapping and pure geometry

- **S-067-R02** Event position (UI → scene): `pos = (eventPos - (previewX, previewY)/dpr) * (dpr / previewScale)` — scene (base-resolution) px relative to the canvas, where `dpr` = device
  pixel ratio, `previewX/previewY` the preview's offset in the main window (UI px), `previewScale`
  the current scaling amount. While dragging, event positions are **rounded to integers** (scene px)
  before use; the press position is also divided by `previewScale/dpr` and rounded once at press
  (so the drag grid is stable).
- **S-067-R03** Point-in-rotated-rect (the hit test core, `FindItemAtPos`): for an item with box
  transform `B` (S-033 `obs_sceneitem_get_box_transform`), a scene point `p` is **inside** iff
  `q = B⁻¹·p` satisfies `0 ≤ q.x ≤ 1 && 0 ≤ q.y ≤ 1` **and** the round-trip is stable:
  `|p.x - (B·q).x| ≤ 0.01 && |p.y - (B·q).y| ≤ 0.01` (the round-trip guards degenerate/invertible
  edges; `0.01` is `CloseFloat`'s default epsilon). Items are skipped when they have no video
  (source output flags), are locked, or are not visible.
- **S-067-R04** `GetItemAtPos(pos, selectBelow)` walks the current scene's items in enumeration
  order (bottom of the scene → top). Every inside item overwrites the result, so the **topmost**
  inside item wins — with the `selectBelow` pass-through rule: while `selectBelow` is set, if the
  current item is **selected**: (a) an item was already found (it lies below this one) → stop
  immediately, keeping the found (non-selected-or-earlier-selected) item; (b) nothing found yet →
  clear `selectBelow`, take this item, and keep walking (a non-selected item above it still wins).
  Net click semantics: the topmost item at the point, except a topmost *selected* item does not
  shadow a non-selected item below it (clicking a selected item re-selects whatever is beneath).
  All call sites pass `selectBelow = true` (hover, click/`DoSelect`, release) except Ctrl-click
  (`DoCtrlSelect`), which passes `false` — plain topmost. The pass-through rule therefore applies on
  hover too: hovering a *selected* item highlights whatever lies beneath it.
- **S-067-R05** `GetItemSize(item)`: if the item has bounds (`bounds_type != OBS_BOUNDS_NONE`): the
  bounds size. Else: \`(max(source_width - crop.left - crop.right, 0), max(source_height - crop.top
  - crop.bottom, 0)) * scale\` (int-truncated source dims, then scaled).
- **S-067-R06** Drag-space matrices (built at handle press, R11): with `UL` = the box transform's
  translation (item top-left in scene px) and `r = itemRot`:
  `itemToScreen = R(r) · T(UL)` (maps item space — top-left origin, axes along the item — to scene
  px), `screenToItem = T(-UL) · R(-r)` (its exact inverse). Drag math works in item space with the
  item's top-left at `(0,0)` and its size `stretchItemSize` at `(1,1)`.
- **S-067-R07** `RotatePos(p, rot)`: `p' = (cos r · p.x − sin r · p.y, sin r · p.x + cos r · p.y)`.

## 4. Hit-testing handles

- **S-067-R08** `GetStretchHandleData(pos, ignoreGroup)` (called at press with `ignoreGroup=false`,
  on hover with `true`): input `pos` scaled by `1/(previewScale/dpr)` (UI px → scene px), hit radius
  `HANDLE_SEL_RADIUS / (previewScale/dpr)`. Walks all scene items (`FindHandleAtPos`):
  - **Selected non-group item** (and selected items inside any group — groups are always descended
    into, selected or not, passing the group's draw transform and adding the group's rotation as an
    angle offset): test the **eight box handles** at unit positions `(0,0), (0.5,0), (1,0), (0,0.5), (1,0.5), (0,1), (0.5,1), (1,1)` through the item box transform, then through the (possibly
    nested) parent group draw transform(s); a handle hits when its distance to `pos` is `< radius`;
    the **closest** handle across all items wins.
  - **The rotation handle**: base point at unit `(0.5, inverty ? 1 : 0)` (i.e. below the item when
    y-flipped with `bounds_type == OBS_BOUNDS_NONE`), offset by `(0, HANDLE_RADIUS · radius · 1.5 − radius)` rotated by the item's angle, then by the group angle offset; angle =
    `atan2(transform.x.y, transform.x.x)` with both components sign-flipped when `scale.x < 0 && bounds_type == OBS_BOUNDS_NONE`. Distance `< radius` → `Rot` handle, recording: `rotateAngle` =
    current item rot (degrees); `rotatePoint` = box center in scene px (`t + x/2 + y/2`);
    `offsetPoint` = `(item pos − rotatePoint)` rotated by `−itemRot`.
  - Unselected non-group items are never handle-tested; unselected groups only contribute their
    selected children.
  - On any hit: `stretchItemSize = GetItemSize(item)`, build R06's matrices from the item's box
    transform and rot, `startCrop` = current crop, `startItemPos` = current pos, `cropSize` =
    source size minus crop; `stretchGroup` = the item's parent group (unless `ignoreGroup`), with
    `invGroupTransform` = inverse of the group draw transform and
    `obs_sceneitem_defer_group_resize_begin(group)` (ended at release, R15).

## 5. Input events

- **S-067-R09** Constructor: mouse tracking on. `Init()` loads `striped_line.effect` (a
  data-file) and the solid base effect. Destructor frees the graphics objects (S-069 R10's SSE
  alignment note applies to the widget itself).
- **S-067-R10** Key events: Space press (not auto-repeat, `fixedScaling` on) → `scrollMode = true`,
  open-hand cursor; Space release (not auto-repeat) → `scrollMode = false`, arrow cursor. All other
  keys pass through to the parent (S-069 R10).
- **S-067-R11** Wheel: in `scrollMode` with `fixedScaling`: `delta.y > 0` → `increaseScalingLevel()`,
  `< 0` → `decreaseScalingLevel()` (S-069 R07: each also enables fixed scaling and emits
  `DisplayResized`); `delta.y == 0` does nothing.
- **S-067-R12** Mouse press:
  1. `scrollMode + fixedScaling + left button` → start drag-scroll (record `scrollingFrom`), closed
     hand; right button in scroll mode first exits scroll mode (arrow cursor).
  1. `locked` → pass through to the parent, nothing else.
  1. Left button: `mouseDown = true`; clear `selectedItems` (under the mutex). `altDown` →
     `cropping = true`. Any of alt/shift/Ctrl → snapshot the **currently selected** items into
     `selectedItems` (box-commit restore, R15).
  1. `startPos` = event pos (R02, rounded); `GetStretchHandleData(startPos, false)`;
     `mouseOverItems = SelectedAtPos(startPos)` (is the point over a *selected* item or selected
     group child — `CheckItemSelected`: groups are descended unconditionally; a group's own box is
     not tested, its children's are, through the group draw transform); `lastMoveOffset = 0`;
     `mousePos = startPos`; `wrapper = obs_scene_save_transform_states(scene, true)`; `changed = false`.
- **S-067-R13** Cursor for a hovered handle (`UpdateCursor`, pure logic — unit-testable): called on
  hover-move with the found handle flags (hover uses `ignoreGroup=true`). Reset the cursor when no
  item or the item is locked, or no flags (unless in scroll mode). For `ITEM_ROT`: open hand. Else
  map flags × rotation octant × flips to a Qt cursor:
  - `octant = round(rotation° / 45)` (rotation normalized to `0..360`); `isCorner = flags has > 1 bit`.
  - `scale.x < 0 && isCorner` → swap `ITEM_LEFT|ITEM_RIGHT`; `scale.y < 0 && isCorner` → swap
    `ITEM_TOP|ITEM_BOTTOM`.
  - `octant % 4 ≥ 2`: corner → swap `ITEM_TOP|ITEM_BOTTOM`; edge → rotate the bits by two positions
    (`(f >> 2) | (f << 2)` masked to 4 bits).
  - `octant % 2 == 1`: corner → keep only the axis whose pair matches (`f % 3 == 0` → vertical pair
    `TOP|BOTTOM`... precisely: `f &= (f % 3 == 0) ? ~TOP & ~BOTTOM : ~LEFT & ~RIGHT`); edge →
    `f % 4 == 0 ? f | (f >> (f/2 − 1)) : f | ((f >> 2) | (f << 2))`.
  - Result → `LEFT|TOP` or `RIGHT|BOTTOM` → `SizeFDiagCursor`; `LEFT|BOTTOM` or `RIGHT|TOP` →
    `SizeBDiagCursor`; `LEFT|RIGHT` → `SizeHorCursor`; `TOP|BOTTOM` → `SizeVerCursor`.
    (The reference's `#define` bit-fiddling is normative as written; the unit tests assert the 8×8×2
    table.)
- **S-067-R14** Mouse move (not pressed): hover — `hoveredPreviewItems = [GetItemAtPos(pos, true)]`
  (under the mutex; empty list when the scene is empty); the **first** hover move also records
  `startPos` and triggers the cursor update (R08 with `ignoreGroup=true` + R13).
- **S-067-R15** Mouse move (pressed): `changed = true` first (always). Drag-scroll: `scrollingOffset += dpr · (pos − scrollingFrom)` (UI px), `scrollingFrom = pos`, emit `DisplayResized`. `locked`:
  return. Then, with `pos` = event pos (R02, rounded), `snapGuides` cleared:
  1. **First move** with no items under the press and no handle: `ProcessClick(startPos)` (R16) +
     recompute `mouseOverItems` — a drag that starts on empty first performs the click.
  1. **Handle** (`stretchHandle != None`): locked item → return. Group children: transform `pos`
     into the group's local space (`invGroupTransform`). `Rot` → `RotateItem(pos)` (R23) + closed
     hand. `cropping` (Alt held at press) → `CropItem(pos)` (R22). Else `StretchItem(pos)` (R21).
  1. **Item** (`mouseOverItems`): size-all cursor; `MoveItems(pos)` (R18).
  1. **Empty**: `selectionBox = true`; cross cursor; first move → `DoSelect(startPos)` (deselects,
     R16); `BoxItems(startPos, pos)` (R17) every move.
     Set `mouseMoved = true`, `mousePos = pos`.
- **S-067-R16** Click (press + release without move, or the first-move case R15.1): with Ctrl →
  `DoCtrlSelect`: topmost item at the point (no pass-through) toggles its selection (nothing at the
  point → no-op). Without Ctrl → `DoSelect`: select exactly the R04 item (all others deselected,
  including group children via `obs_sceneitem_select` recursion in `select_one`; an R04 result of
  "none" deselects everything).
- **S-067-R17** Box selection (`BoxItems`): the rectangle from `startPos` to the current `pos`
  (min/max corners). An item (video, unlocked, visible — R03's skips apply) is in the box iff any
  of: (a) the **current drag point** is inside it (R03 — so a box growing over an item selects it
  even though the rectangle doesn't cover the item); (b) any of the item's box-transform four
  corners or its **center** is strictly inside the rectangle; (c) any of the box's four edges
  (as segments) intersects any of the item box's four edges (`IntersectBox` — segment intersection
  via the standard `CounterClockwise` orientation test, strict: collinear edges do **not** count).
  Result replaces `hoveredPreviewItems` (under the mutex).
- **S-067-R18** `MoveItems(pos)` (item drag): `offset = pos − startPos`; `moveOffset = offset − lastMoveOffset`; unless Ctrl is held: `SnapItemMovement(moveOffset)` (R24); `lastMoveOffset += moveOffset`. Apply to the scene: selected items (recursing into groups) move by `moveOffset`
  (locked skipped); a **non-selected group** containing selected children moves its children by the
  offset transformed into the group's local space (through the inverse group draw transform) —
  i.e. selection works through groups.
- **S-067-R19** `SnapItemMovement(offset)` (pure geometry + config — unit-testable): config keys
  (user config `[BasicWindow]`): `SnappingEnabled` (bool), `ScreenSnapping`, `CenterSnapping`,
  `SourceSnapping` (bools), `SnapDistance` (double, UI px → scene px by `/previewScale`, the clamp
  distance). `SnappingEnabled` off → no snap. Compute the **union box** of all selected items
  (groups contribute the union of their selected descendants, transformed to scene space; a
  selected group also adds its own box), shifted by `offset`:
  - **Screen snap** (`ScreenSnapping`): the shifted box's left/right edges against screen
    `x = 0 / base_width` (x offset), top/bottom against `y = 0 / base_height` (y offset) — each via
    `tryEdgeSnapForOffset` (R19a); on a hit, add a vertical/horizontal guide at the snapped screen
    edge.
  - **Center snap** (`CenterSnapping`): the box's center against the screen center, but only when
    the box does **not** span the whole screen axis (`|screen − boxSize| > clampDist`); on a hit the
    offset centers the box; guide at the screen center.
  - **Item-to-item snap** (`SourceSnapping`): for every **non-selected, visible** item, compare the
    shifted union box against the item's AABB (both in scene px): horizontal candidate = the
    moving box's near/far edge against the item's near/far edge (edge choice from the sign of the
    center delta; "not overlapping" iff `|Δcenter| > (w1 + w2 − 2·clampDist)/2` → use the outer
    edges; overlapping-but-larger moving box inverts the checked edges), then the moving center
    against the item center; vertical analogous. Each candidate goes through R19a (first hit per
    axis wins); guides at the item edge/center. If **any** item hit (offset ≠ ~0) it is used; else
    the screen/center offset is used.
  - **S-067-R19a** `tryEdgeSnapForOffset(moveAxis, checkAxis, clampDist, &offset)`:
    `|checkAxis − moveAxis| < clampDist` **and** the axis offset is still ≈ 0 (`|offset| < EPSILON`
    — the **first** candidate per axis wins, later ones never override) → `offset = checkAxis − moveAxis`, true.
- **S-067-R20** `StretchItem(pos)` (handle drag, non-Alt): `pos3 = screenToItem · pos`; set the
  dragged edge(s) of the item-space rectangle `(tl, br)` (initial `(0,0)`–`stretchItemSize`):
  LEFT → `tl.x = pos3.x`, RIGHT → `br.x = pos3.x`, TOP → `tl.y = pos3.y`, BOTTOM → `br.y = pos3.y`.
  Unless Ctrl: `SnapStretchingToScreen(tl, br)` (R25). If the source size is (0,0) → abort (keeps
  the last transform — a source resized to zero must not freeze the item invisible). `size = br − tl`:
  - **With bounds** (`bounds_type != NONE`): Shift → `ClampAspect` (R21a); swap `tl/br` per axis when
    inverted; `size = |size|`; `obs_sceneitem_set_bounds(size)`.
  - **Without bounds**: `baseSize = sourceSize − crop` (all four sides); **not** Shift →
    `ClampAspect` (R21a) (Q-1: aspect is locked **unless** Shift); `scale = size / baseSize`;
    `obs_sceneitem_set_scale(scale)` (signs preserved — dragging past the anchor flips the item).
  - New item pos = `CalculateStretchPos(tl, br)` (R21b) mapped through `itemToScreen`, rounded,
    `set_pos`.
- **S-067-R21a** `ClampAspect(tl, br, size, baseSize)` (pure — unit-testable):
  `baseAspect = baseSize.x / baseSize.y`, `aspect = size.x / size.y`. Corner handles: `aspect < baseAspect` → `size.x = size.y · baseAspect` (negated when the axis signs disagree), else
  `size.y = size.x / baseAspect` (negated likewise). Top/Bottom center: `size.x = size.y · baseAspect` (sign rule). Left/Right center: `size.y = size.x / baseAspect` (sign rule). "Signs
  disagree" = `size.x·size.y < 0` (one axis negative). Round both size components. Then apply the
  size to the **opposite** edge: LEFT flag → `tl.x = br.x − size.x`; RIGHT → `br.x = tl.x + size.x`;
  TOP → `tl.y = br.y − size.y`; BOTTOM → `br.y = tl.y + size.y`.
- **S-067-R21b** `CalculateStretchPos(tl, br)` (alignment): x = `tl.x` if `ALIGN_LEFT` else `br.x`
  if `ALIGN_RIGHT` else center; y likewise (`ALIGN_TOP`/`ALIGN_BOTTOM`/center).
- **S-067-R22** `CropItem(pos)` (Alt + handle drag): item space `pos3` (R06), clamped per axis to
  `[max_tl, max_br]` where `max_tl = (−crop.left·sx, −crop.top·sy)`, `max_br = (size.x + crop.right·sx, size.y + crop.bottom·sy)` and the min/max functions are **swapped on that axis**
  when the item is flipped (`scale < 0`) and `bounds_type == NONE`. Then, per dragged edge, the
  minimum visible width/height is **2 source px** (scaled): LEFT → `tl.x = min(pos3.x, size.x − 2· sx)`; RIGHT → `br.x = max(pos3.x, 2·sx)`; TOP/BOTTOM analogous. New crop = `startCrop` + delta
  (`round(tl.x / sx)` into `crop.left` for LEFT, `round((size.x − br.x) / sx)` into `crop.right`
  for RIGHT, y analogous). New pos from the item's alignment by **CropItem's own per-axis formula**
  (not R21b's): for the axis, with `align_a` = the item's alignment bits on that axis and `dragged_a`
  = the dragged edge's bit on that axis — `align_a == dragged_a && align_a != 0` → `pos3` (the
  aligned edge follows the mouse); else `align` has `RIGHT`/`BOTTOM` → `size` on that axis (the other
  edge keeps its original position); else `align` has neither `LEFT`/`TOP` → `size/2` (centered);
  else fall through to 0 (`align` is `LEFT`/`TOP`-only and the dragged edge is the other one).
  Mixed/negative alignments differ from `CalculateStretchPos` (R21b) — e.g. `align = LEFT|RIGHT`
  dragging LEFT gives `size.x` here but `tl.x` (= `pos3.x`) there. Mapped through `itemToScreen`,
  rounded; `set_crop` always, `set_pos` only when `bounds_type == NONE` (bounded items keep their
  pos; the bounds absorb the crop) — both inside `defer_update_begin/end`.
- **S-067-R23** `RotateItem(pos)` (Rot handle drag): `angle = atan2(pos − rotatePoint) + 90°`.
  Snapping: **Shift** → snap to the 15° grid (every `i·15 − 90` for `i = 0..24`, threshold `7.5°`
  each). **Ctrl not held** (and no Shift) → snap to the drag-start angle (`rotateAngle`, threshold
  `5°`) and to the 8 diagonals/cardinals `−90…315` in 45° steps (threshold `5°` each). Ctrl+no-Shift
  → free rotation (no snaps). New item pos = `RotatePos(offsetPoint, angle) + rotatePoint`.
  `set_rot(DEG(angle))`, `set_pos`.
- **S-067-R24** `SnapStretchingToScreen(tl, br)` (stretch snapping, non-Ctrl): the four corners of
  the item-space rectangle mapped through `itemToScreen`; their AABB → `GetSnapOffset` (R19's
  screen+center part, item-to-item **not** applied during stretch); the snap offset (scene px)
  converted back to item space (`screenToItem`) and applied to the **moving** edge(s): LEFT →
  `tl.x += offset.x`, RIGHT → `br.x += …`, TOP/BOTTOM analogous.
- **S-067-R25** `GetSnapOffset(tl, br)` = R19's screen+center portion (shared with
  `SnapItemMovement`); guides land in `snapGuides`.
- **S-067-R26** Mouse release (left, `mouseDown`): if `!mouseMoved`: `ProcessClick(pos)` (R16).
  Box commit (R27a). `defer_group_resize_end(stretchGroup)` if one was started; clear
  `stretchItem/Group`, `mouseDown/mouseMoved/cropping/selectionBox`; arrow cursor;
  `hoveredPreviewItems = [topmost item at the release point]`; `selectedItems` cleared;
  `snapGuides` cleared. **Undo**: take `rwrapper = save_transform_states(scene, true)`; if
  `changed` and the two JSON dumps differ → push an undo action named `"Undo.Transform"` + scene
  source name; both undo and redo load the scene by uuid (`obs_get_source_by_uuid`) and apply
  `obs_scene_load_transform_states(json)`.
- **S-067-R27a** Box commit semantics (release, modifiers read at release): plain → every
  `hoveredPreviewItems` item selected. Shift → the press-time `selectedItems` snapshot is
  re-selected, then the box items are selected (additive). Ctrl → snapshot re-selected, then each
  box item **toggles** (against its state after the restore). Alt → snapshot re-selected, then the
  box items are **deselected**.
- **S-067-R27b** Leave event: clear `hoveredPreviewItems` unless a selection box is in progress.

## 6. Scene-item transform actions (`OBSBasic_SceneItems.cpp`)

All actions operate on the **selected** items of the current scene (descending into groups), skip
**locked** items, and wrap in an undo action (payloads = full-scene transform-state JSON, same
loader as R26). `GetItemBox(item)` = the AABB of the four box-transform corners (the item's
rotated bounding box in scene px).

- **S-067-R28** Rotate 90 CW / 90 CCW / 180 (undo `Undo.Transform.Rotate`): for each qualifying
  item: `rot' = rot + Δ` normalized by ±360 while outside `(-360, 360]` (i.e. `rot' ≥ 360 → −360`,
  `rot' ≤ −360 → +360`, once); `set_rot(rot')`; `force_update_transform`; then **preserve the
  pre-rotation bounding-box top-left** by shifting `pos` (`SetItemTL`).
- **S-067-R29** Flip horizontal / vertical (undo `Undo.Transform.HFlip` / `VFlip`): `scale *= (−1, 1)` / `(1, −1)`; `force_update_transform`; preserve the bounding-box top-left (R28).
- **S-067-R30** Fit to screen (`Undo.Transform.FitToScreen`, bounds `OBS_BOUNDS_SCALE_INNER`) /
  Stretch to screen (`Undo.Transform.StretchToScreen`, `OBS_BOUNDS_STRETCH`): `set_info2` with
  `pos = (0,0)`, `scale = (1,1)`, `alignment = LEFT|TOP`, `rot = 0`, `bounds = output size`,
  `bounds_alignment = CENTER`, `crop_to_bounds` preserved.
- **S-067-R31** Center (undo names `Undo.Transform.Center` / `.VCenter` / `.HCenter`; CenterType
  Scene / Vertical / Horizontal): from the source tree's selected items, drop items whose
  `source_width·|scale.x|` or `source_height·|scale.y|` is 0; compute the union AABB of the
  remaining items' boxes; `offset = screenCenter − unionCenter`; shift each item's top-left by
  `offset` (Vertical: x kept; Horizontal: y kept). (This one reads the selection from the source
  tree widget, not from scene item flags.)
- **S-067-R32** Remove selected (undoable — the removal is registered on the undo stack): collect
  selected items (groups contribute their selected children, not the group itself). One item → confirm
  via `QueryRemoveSource(source)` (the source's own remove-confirmation — S-040 area); multiple → a
  yes/no confirm dialog (text `ConfirmRemove.TextMultiple` with the count, default = Yes). Confirmed:
  `BackupScene(scene_source)` (undo data), then per item: remove from its group if grouped,
  `obs_sceneitem_remove(item)`; then `BackupScene(scene_source)` again (redo data); then
  `CreateSceneUndoRedoAction(action_name, undo_data, redo_data)` (`OBSBasic_Scenes.cpp` — the
  `undo_s.add_action` wrapper whose undo/redo callback loads the backup JSON: `"array"` → per entry
  load-or-find the source by name, `obs_source_update` the scene/group settings from the saved data,
  `obs_source_load2`, `RefreshItems`). Action name: multiple → locale key `Undo.Sources.Multi` with
  the count; one → locale key `Undo.Delete` with the item's source name. So removals **are** undoable
  (Ctrl-Z restores the pre-removal backup); the payload is a full `BackupScene` JSON (all item
  sources + the scene), a different family from R26's transform-state JSON but registered the same
  way.

## 7. Rendering (behavioural level)

Drawn on the preview canvas after the scene (S-069 R06 calls `DrawSceneEditing`; the spacing
helpers are drawn by the host): all in canvas space scaled by `previewScale`, skipped when
`locked`.

- **S-067-R33** `DrawSceneEditing`: for every item (groups descend with their draw transform,
  saving/restoring `groupRot`): skip locked / no-video. Draw when **selected** or **hovered**
  (`hoveredPreviewItems`, under the mutex). The **round-trip visibility check** (R03's stability
  test on the four unit corners) skips degenerate items. Selection colors come from the main
  window (`GetSelectionColor` red-ish, `GetCropColor` green-ish, `GetHoverColor` blue-ish — S-069).
  - No bounds & crop active: each side drawn separately — hovered (not selected) → solid hover
    color; `crop.side > 0` → **striped** line (the `striped_line.effect`, stripe count =
    length·scale/15, thickness `HANDLE_RADIUS·dpr/2` relative to the box scale); else solid
    selection color.
  - Else: the box rect in hover (not selected) or selection color.
  - Eight handle squares (size `HANDLE_RADIUS·dpr` ×2, centered on the unit corners/edges, through
    the box transform + `groupRot`-corrected rotation) in the selection color; the rotation handle
    (circle + stem, at 1.5×radius above top-center, rotated by the item rot, mirrored below when
    y-flipped) in the selection color.
- **S-067-R34** `DrawSelectedOverflow`: for selected items whose box is fully within the canvas
  (the round-trip check passes on all four corners — i.e. the *canvas-clipped* item) and not
  hidden by `overflowSelectionHidden` / not an invisible item when `overflowSelectionHidden`:
  draw the item's **overflow texture** (R35) through the box transform with the
  `OBS_EFFECT_REPEAT` solid effect, stripe scale `boxScale / 96`, sRGB framebuffer enabled.
  Groups descend with their draw transform. `overflowAlwaysVisible` extends the check to all items
  (not only selected).
- **S-067-R35** `DrawOverflow` (offscreen): renders the parts of the scene that extend **outside**
  the canvas into the `overflow` texture (created on demand at canvas size); the texture is what
  R34 blits through the box transform, giving the striped "cut off" look. (Exact render pass per
  the reference; the observable contract is the texture content = the scene clipped to the canvas
  complement, in sRGB.)
- **S-067-R36** Selection box (while box-dragging): a quad from `startPos·previewScale` to
  `mousePos·previewScale` (device px, rounded corners), fill `(0.7, 0.7, 0.7, 0.5)`, border
  `(1,1,1,1)` thickness `HANDLE_RADIUS·dpr/2` (a cached 4-vertex buffer).
- **S-067-R37** Snap guides: solid color `(0, 1, 1, 0.8)` (cyan), thickness
  `HANDLE_RADIUS·dpr/2`, endpoints in scene px scaled by `previewScale/dpr`-normalization (divided
  by the viewport, multiplied by `previewScale`), one line per `SnapGuide`, drawn over the canvas.
- **S-067-R38** Spacing helpers (4 lines + labels): only when **exactly one** item is selected
  (not locked, non-zero size, parent group not locked). The item's box sides are resolved through
  the box transform — with the side *labels* (left/right/top/bottom unit points) permuted when the
  item is flipped (`scale < 0`, no bounds) and rotated in 90° steps when the (group-corrected)
  rotation crosses `±45°` (the `HELPER_ROT_BREAKPOINT` ladder, 90° steps to ±360°). For each of the
  four canvas edges: a line from the canvas edge to the item's side at the side's midpoint x/y
  (scene px → viewport-normalized → `previewScale`), in the selection color, thickness
  `dpr·HANDLE_RADIUS/2`; a text label ("Preview spacing label 0..3", bold 16px·dpr, platform font
  Arial/Helvetica/Monospace, outline) showing `px = (edge distance in scene units) · base_width`
  (horizontal) or `· base_height` (vertical), truncated to int, text `"<n> px"`, centered on the
  line offset by `SPACER_LABEL_MARGIN·dpr` + half the label + `HANDLE_RADIUS/viewport` away from
  the item. Lines outside the preview (negative length) are not drawn; `px ≤ 0` not drawn. Labels
  are created once per slot and updated only when the px value changes.
- **S-067-R39** Scrolling and scaling (the parts S-069 defers): `ResetScrollingOffset` = zero.
  `SetScalingLevel(n)`: `n` clamped to `[-32, 32]` (negative levels = zoom out below 1:1 —
  `scalingAmount = ZOOM_SENSITIVITY^n`, so the amount range is `8^-32..8^32` but the UI
  `increase/decrease` only walks up from 0 after enabling fixed scaling); `SetScalingAmount(v)`:
  rescales `scrollingOffset` by `v / oldAmount`, keeps `scalingLevel = round(log(v)/ log(ZOOM_SENSITIVITY))` when not fixed. `increaseScalingLevel`/`decreaseScalingLevel`:
  `SetFixedScaling(true)` + level ± 1 + `DisplayResized`. `resetScalingLevel`: level 0 + reset
  scroll + `DisplayResized`. `ClampScrollingOffsets`: per axis `offset = (baseSize·scalingAmount − targetSize)/2; offset = max(offset, 0); offset += targetSize/2` (zoomed out below the fit scale,
  `baseSize·scalingAmount < targetSize`, the bound is exactly `targetSize/2` — scrolling is locked at
  the canvas centre); `scrollingOffset` clamped to `±offset` (the canvas cannot be scrolled beyond
  its content margins); then `UpdateX/YScrollBar(offset)`: scrollbar range `[-offset, offset]`, page
  step = visible size / min(amount, 1), value = `-scrollingOffset` (signal-blocked);
  `x/yScrollBarChanged` feed back through `SetScrollingOffset` (re-entrancy guarded by
  `updatingX/YScrollBar`).

## 8. Concurrency

- UI thread: all events and state. Render thread (the canvas paint, S-069 R06): reads
  `hoveredPreviewItems`/`selectedItems` under `selectMutex` (the only cross-thread state); the
  `locked`, color and geometry reads are render-time-only. `snapGuides` is written by the UI thread
  (drag) and read by the render — the reference tolerates the benign race (a guide can appear one
  frame late); the port MAY guard it, observable behaviour unchanged.

## 9. Quirks and defects

- **Q-1 (QUIRK)** Aspect-lock inversion: with bounds, **Shift locks** the aspect; without bounds,
  **Shift releases** it (R20). Keep exactly — it is the muscle-memory behaviour.
- **Q-2 (QUIRK)** The box test (R17) includes the item when the *current mouse point* is inside it,
  not just when the box rectangle covers it — a box that starts inside an item keeps that item
  selected even when the rectangle no longer contains it. Keep.
- **Q-3 (QUIRK)** `IntersectBox` uses strict orientation tests — collinear/edge-touching boxes do
  not count as intersecting (R17c). Keep.
- **Q-4 (QUIRK)** `changed` is set at the top of every mouse move, including moves while `locked`
  (R15); the JSON comparison in R26 makes it harmless (no-op drags produce identical dumps). Keep
  the comparison as the gate.
- **Q-5 (QUIRK)** `SetScalingLevel` accepts **negative** levels (zoom out to `8^-32`) — the
  combobox (S-069 R07) only offers ≥ 1:1 presets; keyboard/wheel paths can reach below 1:1 via
  `decreaseScalingLevel`. Keep.
- **Q-6 (QUIRK)** Rotation-handle offset is measured with the **selection** radius (6 px at 1:1)
  scaled, i.e. the handle sits `1.5·radius − radius = 0.5·radius` above the top edge in *scaled*
  px — at high zoom the handle floats further away in scene px (R08). Keep.
- **Q-7 (QUIRK)** `CenterSelectedSceneItems` (R31) reads the selection from the source **tree**
  widget, while every other action uses scene item selection flags — the two can disagree if the
  tree is stale. Keep (the port keeps both paths as described).
- **D-1 (DEFECT)** `CropItem` clamps with `min_x/max_x` chosen by the flip state of the **item**
  (R22), but the `max_tl/max_br` bounds use `startCrop` (drag-start), so a crop dragged across a
  previously-cropped edge can produce negative crop values beyond the source (the source then
  renders with negative crop as libobs allows). Required: keep libobs's negative-crop tolerance as
  the contract; the vectors are not affected (crop values are observable via `get_crop`).
- **D-2 (DEFECT)** `GetSourceSnapOffset` (R19) reads `GetOBSScreenSize()` **per item** (one
  `obs_get_video_info` call per non-selected visible item per move) — O(n) video-info queries per
  mouse move. Required: the port MAY hoist the query per call (identical results; performance only).

## 10. Conformance coverage

| Rule(s)                                                                                                                                                                                                      | Coverage                                                                                                     |
| ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------ |
| R03 (point-in-rotated-rect + round-trip), R04 (pass-through), R13 (cursor table), R17 (box test incl. `IntersectBox`), R19/R19a (snap offsets, first-wins), R21a (`ClampAspect`), R23 (rotation snap ladder) | Rust unit tests in the preview crate (P6-07.9 Done-when: "geometry tests green") — the pure functions, no Qt |
| R05–R08, R10–R12, R14–R18, R20–R27 (event wiring, drag state machine)                                                                                                                                        | none — mouse-driven; verified by the P6-07.2 port smoke (select/drag/stretch/crop/rotate in a real preview)  |
| R28–R32 (transform actions)                                                                                                                                                                                  | none — verified by the port smoke + the scene state they leave (transform states are the S-033 domain)       |
| R33–R39 (rendering/scrolling)                                                                                                                                                                                | none — visual; the colors/thicknesses above are the review checklist                                         |

## 11. Open questions

1. `GetCameraIcon()` is called inside `DrawSelectedItem` (R33) without its result being used in
   that path — a reference-side leftover; the port may drop the call (no observable effect).
1. The overflow texture (R35) is recreated on canvas resize (S-069's `DisplayResized` path); the
   exact invalidation point is S-069's, the content contract is here.
1. `HELPER_ROT_BREAKPOINT`'s side-permutation ladder (R38) is labelled "hacky" in the reference;
   the unit tests pin the 9 rotation buckets (−360..360 in 45° steps) rather than the loop's shape.
