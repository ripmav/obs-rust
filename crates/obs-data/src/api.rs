//! S-014 §5.2–§5.5, §5.10–§5.11 — the typed object API: name-based and
//! item-based setters/getters for the three layers, `has`/`unset`,
//! vec/quat and frames-per-second helpers.
//!
//! NULL `D` / missing names read as the type's zero value (R20); the safe
//! API cannot pass them. Strings are byte strings internally; the safe
//! API renders them as UTF-8 (lossy for invalid bytes, which only the
//! FFI can produce).

use obs_math::{Quat, Vec2, Vec3, Vec4};

use crate::model::{
    ObsData, ObsDataArray, ObsDataItem, Value, data_find, effective_value, item_layer_value,
    item_set_layer, set_layer_value, unset_layer,
};

/// The `option` out-parameter of [`data_get_frames_per_second`] (R66):
/// mirrors the C `const char **` — `NotRequested` is a NULL pointer,
/// `Unset` is a passed pointer that the call did not set.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum FpsOption {
    /// The C NULL option pointer: the call never touches it.
    NotRequested,
    /// A passed pointer the call did not set (printed `<unset>` by the
    /// conformance runner).
    Unset,
    /// The option member's raw bytes (its `get_string`, `""` for a
    /// non-string — the C option is a byte string).
    Value(Vec<u8>),
}

// ---------------------------------------------------------------------------
// name-based setters (R10–R12)
// ---------------------------------------------------------------------------

/// R10: user-layer setters. `set_obj`/`set_array` with `None` store a
/// **present** NULL object/array (R26).
pub fn data_set_string(d: &ObsData, name: &str, v: &str) {
    set_layer_value(
        &d.inner,
        crate::model::Layer::User,
        name.as_bytes(),
        Value::Str(v.as_bytes().to_vec()),
    )
}
pub fn data_set_int(d: &ObsData, name: &str, v: i64) {
    set_layer_value(
        &d.inner,
        crate::model::Layer::User,
        name.as_bytes(),
        Value::Int(v),
    )
}
/// The 64 bits are stored as the number's bits (the C `uint64`/`int64`
/// union overlap); [`data_get_uint`] gives them back unchanged.
pub fn data_set_uint(d: &ObsData, name: &str, v: u64) {
    set_layer_value(
        &d.inner,
        crate::model::Layer::User,
        name.as_bytes(),
        Value::Int(v as i64),
    )
}
pub fn data_set_double(d: &ObsData, name: &str, v: f64) {
    set_layer_value(
        &d.inner,
        crate::model::Layer::User,
        name.as_bytes(),
        Value::Dbl(v),
    )
}
pub fn data_set_bool(d: &ObsData, name: &str, v: bool) {
    set_layer_value(
        &d.inner,
        crate::model::Layer::User,
        name.as_bytes(),
        Value::Bool(v),
    )
}
pub fn data_set_obj(d: &ObsData, name: &str, v: Option<&ObsData>) {
    set_layer_value(
        &d.inner,
        crate::model::Layer::User,
        name.as_bytes(),
        Value::Obj(v.map(|o| o.inner.clone())),
    )
}
pub fn data_set_array(d: &ObsData, name: &str, v: Option<&ObsDataArray>) {
    set_layer_value(
        &d.inner,
        crate::model::Layer::User,
        name.as_bytes(),
        Value::Arr(v.map(|a| a.inner.clone())),
    )
}

/// R11: default-layer setters — an existing item of a different type is
/// ignored (including creating nothing).
pub fn data_set_default_string(d: &ObsData, name: &str, v: &str) {
    set_layer_value(
        &d.inner,
        crate::model::Layer::Default,
        name.as_bytes(),
        Value::Str(v.as_bytes().to_vec()),
    )
}
pub fn data_set_default_int(d: &ObsData, name: &str, v: i64) {
    set_layer_value(
        &d.inner,
        crate::model::Layer::Default,
        name.as_bytes(),
        Value::Int(v),
    )
}
pub fn data_set_default_uint(d: &ObsData, name: &str, v: u64) {
    set_layer_value(
        &d.inner,
        crate::model::Layer::Default,
        name.as_bytes(),
        Value::Int(v as i64),
    )
}
pub fn data_set_default_double(d: &ObsData, name: &str, v: f64) {
    set_layer_value(
        &d.inner,
        crate::model::Layer::Default,
        name.as_bytes(),
        Value::Dbl(v),
    )
}
pub fn data_set_default_bool(d: &ObsData, name: &str, v: bool) {
    set_layer_value(
        &d.inner,
        crate::model::Layer::Default,
        name.as_bytes(),
        Value::Bool(v),
    )
}
pub fn data_set_default_obj(d: &ObsData, name: &str, v: Option<&ObsData>) {
    set_layer_value(
        &d.inner,
        crate::model::Layer::Default,
        name.as_bytes(),
        Value::Obj(v.map(|o| o.inner.clone())),
    )
}
pub fn data_set_default_array(d: &ObsData, name: &str, v: Option<&ObsDataArray>) {
    set_layer_value(
        &d.inner,
        crate::model::Layer::Default,
        name.as_bytes(),
        Value::Arr(v.map(|a| a.inner.clone())),
    )
}

/// R12: autoselect-layer setters (deprecated in the C header, still
/// part of the API).
pub fn data_set_autoselect_string(d: &ObsData, name: &str, v: &str) {
    set_layer_value(
        &d.inner,
        crate::model::Layer::Autoselect,
        name.as_bytes(),
        Value::Str(v.as_bytes().to_vec()),
    )
}
pub fn data_set_autoselect_int(d: &ObsData, name: &str, v: i64) {
    set_layer_value(
        &d.inner,
        crate::model::Layer::Autoselect,
        name.as_bytes(),
        Value::Int(v),
    )
}
pub fn data_set_autoselect_uint(d: &ObsData, name: &str, v: u64) {
    set_layer_value(
        &d.inner,
        crate::model::Layer::Autoselect,
        name.as_bytes(),
        Value::Int(v as i64),
    )
}
pub fn data_set_autoselect_double(d: &ObsData, name: &str, v: f64) {
    set_layer_value(
        &d.inner,
        crate::model::Layer::Autoselect,
        name.as_bytes(),
        Value::Dbl(v),
    )
}
pub fn data_set_autoselect_bool(d: &ObsData, name: &str, v: bool) {
    set_layer_value(
        &d.inner,
        crate::model::Layer::Autoselect,
        name.as_bytes(),
        Value::Bool(v),
    )
}
pub fn data_set_autoselect_obj(d: &ObsData, name: &str, v: Option<&ObsData>) {
    set_layer_value(
        &d.inner,
        crate::model::Layer::Autoselect,
        name.as_bytes(),
        Value::Obj(v.map(|o| o.inner.clone())),
    )
}
pub fn data_set_autoselect_array(d: &ObsData, name: &str, v: Option<&ObsDataArray>) {
    set_layer_value(
        &d.inner,
        crate::model::Layer::Autoselect,
        name.as_bytes(),
        Value::Arr(v.map(|a| a.inner.clone())),
    )
}

// ---------------------------------------------------------------------------
// name-based getters (R20–R24, R26)
// ---------------------------------------------------------------------------

fn eff_value(d: &ObsData, name: &str) -> Option<Value> {
    data_find(d, name).and_then(|it| {
        let b = it.borrow();
        effective_value(&b).cloned()
    })
}

fn layer_of(d: &ObsData, name: &str, layer: crate::model::Layer) -> Option<Value> {
    data_find(d, name)
        .and_then(|it| item_layer_value(&crate::model::ObsDataItem { item: it }, layer))
}

/// R20: the effective value as a string; a missing item, a type mismatch
/// or an absent effective value reads as `""`.
pub fn data_get_string(d: &ObsData, name: &str) -> String {
    match eff_value(d, name) {
        Some(Value::Str(b)) => String::from_utf8_lossy(&b).into_owned(),
        _ => String::new(),
    }
}

/// R20/R22: the effective number; a double truncates toward zero (out of
/// `i64` range or NaN saturates, D5), a non-number item reads as `0`.
pub fn data_get_int(d: &ObsData, name: &str) -> i64 {
    data_get_int_bytes(d, name.as_bytes())
}

/// The byte-exact form of [`data_get_int`] (the C name is a byte string).
pub fn data_get_int_bytes(d: &ObsData, name: &[u8]) -> i64 {
    match eff_value_bytes(d, name) {
        Some(Value::Int(i)) => i,
        Some(Value::Dbl(f)) => f.trunc() as i64,
        _ => 0,
    }
}

pub fn data_get_uint(d: &ObsData, name: &str) -> u64 {
    match eff_value(d, name) {
        Some(Value::Int(i)) => i as u64,
        Some(Value::Dbl(f)) => f.trunc() as u64,
        _ => 0,
    }
}

/// R20/R22: an int member converts to a double (round to nearest).
pub fn data_get_double(d: &ObsData, name: &str) -> f64 {
    data_get_double_bytes(d, name.as_bytes())
}

/// The byte-exact form of [`data_get_double`].
pub fn data_get_double_bytes(d: &ObsData, name: &[u8]) -> f64 {
    match eff_value_bytes(d, name) {
        Some(Value::Int(i)) => i as f64,
        Some(Value::Dbl(f)) => f,
        _ => 0.0,
    }
}

pub fn data_get_bool(d: &ObsData, name: &str) -> bool {
    data_get_bool_bytes(d, name.as_bytes())
}

/// The byte-exact form of [`data_get_bool`].
pub fn data_get_bool_bytes(d: &ObsData, name: &[u8]) -> bool {
    matches!(eff_value_bytes(d, name), Some(Value::Bool(true)))
}

/// R20/R02/R26: a **new reference** to the effective object; a present
/// NULL object (or a non-object) reads as `None` without falling back to
/// a default.
pub fn data_get_obj(d: &ObsData, name: &str) -> Option<ObsData> {
    data_get_obj_bytes(d, name.as_bytes())
}

/// The byte-exact form of [`data_get_obj`].
pub fn data_get_obj_bytes(d: &ObsData, name: &[u8]) -> Option<ObsData> {
    match eff_value_bytes(d, name) {
        Some(Value::Obj(Some(o))) => Some(ObsData { inner: o }),
        _ => None,
    }
}

pub fn data_get_array(d: &ObsData, name: &str) -> Option<ObsDataArray> {
    data_get_array_bytes(d, name.as_bytes())
}

/// The byte-exact form of [`data_get_array`].
pub fn data_get_array_bytes(d: &ObsData, name: &[u8]) -> Option<ObsDataArray> {
    match eff_value_bytes(d, name) {
        Some(Value::Arr(Some(a))) => Some(ObsDataArray { inner: a }),
        _ => None,
    }
}

/// R21: default-layer getters (absent layer or type mismatch: zero value).
pub fn data_get_default_string(d: &ObsData, name: &str) -> String {
    match layer_of(d, name, crate::model::Layer::Default) {
        Some(Value::Str(b)) => String::from_utf8_lossy(&b).into_owned(),
        _ => String::new(),
    }
}
pub fn data_get_default_int(d: &ObsData, name: &str) -> i64 {
    data_get_default_int_bytes(d, name.as_bytes())
}

/// The byte-exact form of [`data_get_default_int`].
pub fn data_get_default_int_bytes(d: &ObsData, name: &[u8]) -> i64 {
    match layer_of_bytes(d, name, crate::model::Layer::Default) {
        Some(Value::Int(i)) => i,
        Some(Value::Dbl(f)) => f.trunc() as i64,
        _ => 0,
    }
}
pub fn data_get_default_uint(d: &ObsData, name: &str) -> u64 {
    match layer_of(d, name, crate::model::Layer::Default) {
        Some(Value::Int(i)) => i as u64,
        Some(Value::Dbl(f)) => f.trunc() as u64,
        _ => 0,
    }
}
pub fn data_get_default_double(d: &ObsData, name: &str) -> f64 {
    data_get_default_double_bytes(d, name.as_bytes())
}

/// The byte-exact form of [`data_get_default_double`].
pub fn data_get_default_double_bytes(d: &ObsData, name: &[u8]) -> f64 {
    match layer_of_bytes(d, name, crate::model::Layer::Default) {
        Some(Value::Int(i)) => i as f64,
        Some(Value::Dbl(f)) => f,
        _ => 0.0,
    }
}
pub fn data_get_default_bool(d: &ObsData, name: &str) -> bool {
    data_get_default_bool_bytes(d, name.as_bytes())
}

/// The byte-exact form of [`data_get_default_bool`].
pub fn data_get_default_bool_bytes(d: &ObsData, name: &[u8]) -> bool {
    matches!(
        layer_of_bytes(d, name, crate::model::Layer::Default),
        Some(Value::Bool(true))
    )
}
pub fn data_get_default_obj(d: &ObsData, name: &str) -> Option<ObsData> {
    data_get_default_obj_bytes(d, name.as_bytes())
}

/// The byte-exact form of [`data_get_default_obj`].
pub fn data_get_default_obj_bytes(d: &ObsData, name: &[u8]) -> Option<ObsData> {
    match layer_of_bytes(d, name, crate::model::Layer::Default) {
        Some(Value::Obj(Some(o))) => Some(ObsData { inner: o }),
        _ => None,
    }
}
pub fn data_get_default_array(d: &ObsData, name: &str) -> Option<ObsDataArray> {
    data_get_default_array_bytes(d, name.as_bytes())
}

/// The byte-exact form of [`data_get_default_array`].
pub fn data_get_default_array_bytes(d: &ObsData, name: &[u8]) -> Option<ObsDataArray> {
    match layer_of_bytes(d, name, crate::model::Layer::Default) {
        Some(Value::Arr(Some(a))) => Some(ObsDataArray { inner: a }),
        _ => None,
    }
}

/// R21: autoselect-layer getters.
pub fn data_get_autoselect_string(d: &ObsData, name: &str) -> String {
    match layer_of(d, name, crate::model::Layer::Autoselect) {
        Some(Value::Str(b)) => String::from_utf8_lossy(&b).into_owned(),
        _ => String::new(),
    }
}
pub fn data_get_autoselect_int(d: &ObsData, name: &str) -> i64 {
    data_get_autoselect_int_bytes(d, name.as_bytes())
}

/// The byte-exact form of [`data_get_autoselect_int`].
pub fn data_get_autoselect_int_bytes(d: &ObsData, name: &[u8]) -> i64 {
    match layer_of_bytes(d, name, crate::model::Layer::Autoselect) {
        Some(Value::Int(i)) => i,
        Some(Value::Dbl(f)) => f.trunc() as i64,
        _ => 0,
    }
}
pub fn data_get_autoselect_uint(d: &ObsData, name: &str) -> u64 {
    match layer_of(d, name, crate::model::Layer::Autoselect) {
        Some(Value::Int(i)) => i as u64,
        Some(Value::Dbl(f)) => f.trunc() as u64,
        _ => 0,
    }
}
pub fn data_get_autoselect_double(d: &ObsData, name: &str) -> f64 {
    data_get_autoselect_double_bytes(d, name.as_bytes())
}

/// The byte-exact form of [`data_get_autoselect_double`].
pub fn data_get_autoselect_double_bytes(d: &ObsData, name: &[u8]) -> f64 {
    match layer_of_bytes(d, name, crate::model::Layer::Autoselect) {
        Some(Value::Int(i)) => i as f64,
        Some(Value::Dbl(f)) => f,
        _ => 0.0,
    }
}
pub fn data_get_autoselect_bool(d: &ObsData, name: &str) -> bool {
    data_get_autoselect_bool_bytes(d, name.as_bytes())
}

/// The byte-exact form of [`data_get_autoselect_bool`].
pub fn data_get_autoselect_bool_bytes(d: &ObsData, name: &[u8]) -> bool {
    matches!(
        layer_of_bytes(d, name, crate::model::Layer::Autoselect),
        Some(Value::Bool(true))
    )
}
pub fn data_get_autoselect_obj(d: &ObsData, name: &str) -> Option<ObsData> {
    data_get_autoselect_obj_bytes(d, name.as_bytes())
}

/// The byte-exact form of [`data_get_autoselect_obj`].
pub fn data_get_autoselect_obj_bytes(d: &ObsData, name: &[u8]) -> Option<ObsData> {
    match layer_of_bytes(d, name, crate::model::Layer::Autoselect) {
        Some(Value::Obj(Some(o))) => Some(ObsData { inner: o }),
        _ => None,
    }
}
pub fn data_get_autoselect_array(d: &ObsData, name: &str) -> Option<ObsDataArray> {
    data_get_autoselect_array_bytes(d, name.as_bytes())
}

/// The byte-exact form of [`data_get_autoselect_array`].
pub fn data_get_autoselect_array_bytes(d: &ObsData, name: &[u8]) -> Option<ObsDataArray> {
    match layer_of_bytes(d, name, crate::model::Layer::Autoselect) {
        Some(Value::Arr(Some(a))) => Some(ObsDataArray { inner: a }),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// byte-exact forms (S-014 §3.1: names and string values are byte strings —
// they may be invalid UTF-8 once set through the FFI. The `&str` API above
// renders them lossily; every name-taking function has a `_bytes` twin and
// the FFI layer routes the whole C surface through those (bug review round
// 1: the setters were byte-exact while the lookups were lossy, so a name
// stored as raw bytes was unreachable/unerasable): the JSON writer then
// omits the members whose key or string value
// is invalid (QUIRK Q5), and the conformance `12-json-write` vector pins the
// whole path — the swap gate caught the lossy round trip (ODD L103))
// ---------------------------------------------------------------------------

/// The byte-exact form of [`data_set_string`]: the name and the value are
/// raw bytes (invalid UTF-8 stored as-is — Q5 omits the member from the
/// JSON output).
pub fn data_set_string_bytes(d: &ObsData, name: &[u8], v: &[u8]) {
    set_layer_value(
        &d.inner,
        crate::model::Layer::User,
        name,
        Value::Str(v.to_vec()),
    );
}
/// The byte-exact form of [`data_set_int`].
pub fn data_set_int_bytes(d: &ObsData, name: &[u8], v: i64) {
    set_layer_value(&d.inner, crate::model::Layer::User, name, Value::Int(v));
}
/// The byte-exact form of [`data_set_double`].
pub fn data_set_double_bytes(d: &ObsData, name: &[u8], v: f64) {
    set_layer_value(&d.inner, crate::model::Layer::User, name, Value::Dbl(v));
}
/// The byte-exact form of [`data_set_bool`].
pub fn data_set_bool_bytes(d: &ObsData, name: &[u8], v: bool) {
    set_layer_value(&d.inner, crate::model::Layer::User, name, Value::Bool(v));
}
/// The byte-exact form of [`data_set_obj`].
pub fn data_set_obj_bytes(d: &ObsData, name: &[u8], v: Option<&ObsData>) {
    set_layer_value(
        &d.inner,
        crate::model::Layer::User,
        name,
        Value::Obj(v.map(|o| o.inner.clone())),
    );
}
/// The byte-exact form of [`data_set_array`].
pub fn data_set_array_bytes(d: &ObsData, name: &[u8], v: Option<&ObsDataArray>) {
    set_layer_value(
        &d.inner,
        crate::model::Layer::User,
        name,
        Value::Arr(v.map(|a| a.inner.clone())),
    );
}

/// The byte-exact default-layer form of [`data_set_default_string`].
pub fn data_set_default_string_bytes(d: &ObsData, name: &[u8], v: &[u8]) {
    set_layer_value(
        &d.inner,
        crate::model::Layer::Default,
        name,
        Value::Str(v.to_vec()),
    );
}
/// The byte-exact default-layer form of [`data_set_default_int`].
pub fn data_set_default_int_bytes(d: &ObsData, name: &[u8], v: i64) {
    set_layer_value(&d.inner, crate::model::Layer::Default, name, Value::Int(v));
}
/// The byte-exact default-layer form of [`data_set_default_double`].
pub fn data_set_default_double_bytes(d: &ObsData, name: &[u8], v: f64) {
    set_layer_value(&d.inner, crate::model::Layer::Default, name, Value::Dbl(v));
}
/// The byte-exact default-layer form of [`data_set_default_bool`].
pub fn data_set_default_bool_bytes(d: &ObsData, name: &[u8], v: bool) {
    set_layer_value(&d.inner, crate::model::Layer::Default, name, Value::Bool(v));
}
/// The byte-exact default-layer form of [`data_set_default_obj`].
pub fn data_set_default_obj_bytes(d: &ObsData, name: &[u8], v: Option<&ObsData>) {
    set_layer_value(
        &d.inner,
        crate::model::Layer::Default,
        name,
        Value::Obj(v.map(|o| o.inner.clone())),
    );
}
/// The byte-exact default-layer form of [`data_set_default_array`].
pub fn data_set_default_array_bytes(d: &ObsData, name: &[u8], v: Option<&ObsDataArray>) {
    set_layer_value(
        &d.inner,
        crate::model::Layer::Default,
        name,
        Value::Arr(v.map(|a| a.inner.clone())),
    );
}

/// The byte-exact autoselect-layer form of [`data_set_autoselect_string`].
pub fn data_set_autoselect_string_bytes(d: &ObsData, name: &[u8], v: &[u8]) {
    set_layer_value(
        &d.inner,
        crate::model::Layer::Autoselect,
        name,
        Value::Str(v.to_vec()),
    );
}
/// The byte-exact autoselect-layer form of [`data_set_autoselect_int`].
pub fn data_set_autoselect_int_bytes(d: &ObsData, name: &[u8], v: i64) {
    set_layer_value(
        &d.inner,
        crate::model::Layer::Autoselect,
        name,
        Value::Int(v),
    );
}
/// The byte-exact autoselect-layer form of [`data_set_autoselect_double`].
pub fn data_set_autoselect_double_bytes(d: &ObsData, name: &[u8], v: f64) {
    set_layer_value(
        &d.inner,
        crate::model::Layer::Autoselect,
        name,
        Value::Dbl(v),
    );
}
/// The byte-exact autoselect-layer form of [`data_set_autoselect_bool`].
pub fn data_set_autoselect_bool_bytes(d: &ObsData, name: &[u8], v: bool) {
    set_layer_value(
        &d.inner,
        crate::model::Layer::Autoselect,
        name,
        Value::Bool(v),
    );
}
/// The byte-exact autoselect-layer form of [`data_set_autoselect_obj`].
pub fn data_set_autoselect_obj_bytes(d: &ObsData, name: &[u8], v: Option<&ObsData>) {
    set_layer_value(
        &d.inner,
        crate::model::Layer::Autoselect,
        name,
        Value::Obj(v.map(|o| o.inner.clone())),
    );
}
/// The byte-exact autoselect-layer form of [`data_set_autoselect_array`].
pub fn data_set_autoselect_array_bytes(d: &ObsData, name: &[u8], v: Option<&ObsDataArray>) {
    set_layer_value(
        &d.inner,
        crate::model::Layer::Autoselect,
        name,
        Value::Arr(v.map(|a| a.inner.clone())),
    );
}

/// The byte-exact item-form of [`data_item_set_string`] (the item name is
/// fixed at creation; the value is the byte string).
pub fn data_item_set_string_bytes(it: &ObsDataItem, v: &[u8]) {
    item_set_layer(&it.item, crate::model::Layer::User, Value::Str(v.to_vec()));
}
/// The byte-exact item-form of [`data_item_set_default_string`].
pub fn data_item_set_default_string_bytes(it: &ObsDataItem, v: &[u8]) {
    item_set_layer(
        &it.item,
        crate::model::Layer::Default,
        Value::Str(v.to_vec()),
    );
}
/// The byte-exact item-form of [`data_item_set_autoselect_string`].
pub fn data_item_set_autoselect_string_bytes(it: &ObsDataItem, v: &[u8]) {
    item_set_layer(
        &it.item,
        crate::model::Layer::Autoselect,
        Value::Str(v.to_vec()),
    );
}

fn eff_value_bytes(d: &ObsData, name: &[u8]) -> Option<Value> {
    crate::model::data_find_bytes(d, name).and_then(|it| {
        let b = it.borrow();
        effective_value(&b).cloned()
    })
}

fn layer_of_bytes(d: &ObsData, name: &[u8], layer: crate::model::Layer) -> Option<Value> {
    crate::model::data_find_bytes(d, name)
        .and_then(|it| item_layer_value(&crate::model::ObsDataItem { item: it }, layer))
}

/// The byte-exact form of [`data_get_string`]: the effective string's raw
/// bytes (`None` for a missing item, a type mismatch or an absent effective
/// value — the C `get_item_data` contract).
pub fn data_get_string_bytes(d: &ObsData, name: &[u8]) -> Option<Vec<u8>> {
    match eff_value_bytes(d, name) {
        Some(Value::Str(b)) => Some(b),
        _ => None,
    }
}
/// The byte-exact default-layer form of [`data_get_default_string`].
pub fn data_get_default_string_bytes(d: &ObsData, name: &[u8]) -> Option<Vec<u8>> {
    match layer_of_bytes(d, name, crate::model::Layer::Default) {
        Some(Value::Str(b)) => Some(b),
        _ => None,
    }
}
/// The byte-exact autoselect-layer form of [`data_get_autoselect_string`].
pub fn data_get_autoselect_string_bytes(d: &ObsData, name: &[u8]) -> Option<Vec<u8>> {
    match layer_of_bytes(d, name, crate::model::Layer::Autoselect) {
        Some(Value::Str(b)) => Some(b),
        _ => None,
    }
}

/// The byte-exact item form of [`data_item_get_string`] (the effective
/// value, as [`item_effective`]).
pub fn data_item_get_string_bytes(it: &ObsDataItem) -> Option<Vec<u8>> {
    match item_effective(it) {
        Some(Value::Str(b)) => Some(b),
        _ => None,
    }
}
/// The byte-exact item form of [`data_item_get_default_string`].
pub fn data_item_get_default_string_bytes(it: &ObsDataItem) -> Option<Vec<u8>> {
    let b = it.item.borrow();
    match &b.default {
        Some(Value::Str(v)) => Some(v.clone()),
        _ => None,
    }
}
/// The byte-exact item form of [`data_item_get_autoselect_string`].
pub fn data_item_get_autoselect_string_bytes(it: &ObsDataItem) -> Option<Vec<u8>> {
    let b = it.item.borrow();
    match &b.autoselect {
        Some(Value::Str(v)) => Some(v.clone()),
        _ => None,
    }
}
/// The item name's raw bytes (the C name is a byte string; the lossy
/// [`data_item_get_name`] renders it).
pub fn data_item_get_name_bytes(it: &ObsDataItem) -> Vec<u8> {
    it.item.borrow().name.clone()
}

// ---------------------------------------------------------------------------
// presence / unset (R24, R30)
// ---------------------------------------------------------------------------

/// R24: true iff the item exists and the user layer is present (a present
/// NULL object/array value counts).
pub fn data_has_user_value(d: &ObsData, name: &str) -> bool {
    data_has_user_value_bytes(d, name.as_bytes())
}

/// The byte-exact form of [`data_has_user_value`].
pub fn data_has_user_value_bytes(d: &ObsData, name: &[u8]) -> bool {
    crate::model::data_find_bytes(d, name)
        .map(|it| it.borrow().user.is_some())
        .unwrap_or(false)
}
pub fn data_has_default_value(d: &ObsData, name: &str) -> bool {
    data_has_default_value_bytes(d, name.as_bytes())
}

/// The byte-exact form of [`data_has_default_value`].
pub fn data_has_default_value_bytes(d: &ObsData, name: &[u8]) -> bool {
    crate::model::data_find_bytes(d, name)
        .map(|it| it.borrow().default.is_some())
        .unwrap_or(false)
}
pub fn data_has_autoselect_value(d: &ObsData, name: &str) -> bool {
    data_has_autoselect_value_bytes(d, name.as_bytes())
}

/// The byte-exact form of [`data_has_autoselect_value`].
pub fn data_has_autoselect_value_bytes(d: &ObsData, name: &[u8]) -> bool {
    crate::model::data_find_bytes(d, name)
        .map(|it| it.borrow().autoselect.is_some())
        .unwrap_or(false)
}

/// R30: remove just the user layer (the item stays, possibly as a shell).
pub fn data_unset_user_value(d: &ObsData, name: &str) {
    data_unset_user_value_bytes(d, name.as_bytes())
}

/// The byte-exact form of [`data_unset_user_value`].
pub fn data_unset_user_value_bytes(d: &ObsData, name: &[u8]) {
    unset_layer(&d.inner, crate::model::Layer::User, name)
}
pub fn data_unset_default_value(d: &ObsData, name: &str) {
    data_unset_default_value_bytes(d, name.as_bytes())
}

/// The byte-exact form of [`data_unset_default_value`].
pub fn data_unset_default_value_bytes(d: &ObsData, name: &[u8]) {
    unset_layer(&d.inner, crate::model::Layer::Default, name)
}
pub fn data_unset_autoselect_value(d: &ObsData, name: &str) {
    data_unset_autoselect_value_bytes(d, name.as_bytes())
}

/// The byte-exact form of [`data_unset_autoselect_value`].
pub fn data_unset_autoselect_value_bytes(d: &ObsData, name: &[u8]) {
    unset_layer(&d.inner, crate::model::Layer::Autoselect, name)
}

/// R31: remove the item (handles to it stay valid, R41).
pub fn data_erase(d: &ObsData, name: &str) {
    data_erase_bytes(d, name.as_bytes())
}

/// The byte-exact form of [`data_erase`].
pub fn data_erase_bytes(d: &ObsData, name: &[u8]) {
    crate::model::erase_inner(&d.inner, name)
}

/// R31: remove the user layer of every item (the items stay, with their
/// default/autoselect layers, or as shells).
pub fn data_clear(d: &ObsData) {
    crate::model::clear_inner(&d.inner)
}

/// Pointer identity of two objects (the conformance runner's `same`).
pub fn data_same(a: &ObsData, b: &ObsData) -> bool {
    std::rc::Rc::ptr_eq(&a.inner, &b.inner)
}

// ---------------------------------------------------------------------------
// vec / quat helpers (R60–R61)
// ---------------------------------------------------------------------------

fn vec_obj(f: &[(f32, &str)]) -> ObsData {
    let o = ObsData::create();
    for (value, name) in f {
        set_layer_value(
            &o.inner,
            crate::model::Layer::User,
            name.as_bytes(),
            Value::Dbl(*value as f64),
        );
    }
    o
}

/// R60: stores a **new object** with double members `x`,`y` (in order) as
/// the user-layer value; floats widen exactly to doubles.
pub fn data_set_vec2(d: &ObsData, name: &str, v: &Vec2) {
    data_set_vec2_bytes(d, name.as_bytes(), v)
}
/// The byte-exact form of [`data_set_vec2`].
pub fn data_set_vec2_bytes(d: &ObsData, name: &[u8], v: &Vec2) {
    data_set_obj_bytes(d, name, Some(&vec_obj(&[(v.x, "x"), (v.y, "y")])))
}
pub fn data_set_vec3(d: &ObsData, name: &str, v: &Vec3) {
    data_set_vec3_bytes(d, name.as_bytes(), v)
}
/// The byte-exact form of [`data_set_vec3`].
pub fn data_set_vec3_bytes(d: &ObsData, name: &[u8], v: &Vec3) {
    data_set_obj_bytes(
        d,
        name,
        Some(&vec_obj(&[(v.x, "x"), (v.y, "y"), (v.z, "z")])),
    )
}
pub fn data_set_vec4(d: &ObsData, name: &str, v: &Vec4) {
    data_set_vec4_bytes(d, name.as_bytes(), v)
}
/// The byte-exact form of [`data_set_vec4`].
pub fn data_set_vec4_bytes(d: &ObsData, name: &[u8], v: &Vec4) {
    data_set_obj_bytes(
        d,
        name,
        Some(&vec_obj(&[(v.x, "x"), (v.y, "y"), (v.z, "z"), (v.w, "w")])),
    )
}
/// R60: a quat is stored like vec4 (member order `x,y,z,w`).
pub fn data_set_quat(d: &ObsData, name: &str, v: &Quat) {
    data_set_quat_bytes(d, name.as_bytes(), v)
}
/// The byte-exact form of [`data_set_quat`].
pub fn data_set_quat_bytes(d: &ObsData, name: &[u8], v: &Quat) {
    data_set_obj_bytes(
        d,
        name,
        Some(&vec_obj(&[(v.x, "x"), (v.y, "y"), (v.z, "z"), (v.w, "w")])),
    )
}

pub fn data_set_default_vec2(d: &ObsData, name: &str, v: &Vec2) {
    data_set_default_vec2_bytes(d, name.as_bytes(), v)
}
/// The byte-exact form of [`data_set_default_vec2`].
pub fn data_set_default_vec2_bytes(d: &ObsData, name: &[u8], v: &Vec2) {
    data_set_default_obj_bytes(d, name, Some(&vec_obj(&[(v.x, "x"), (v.y, "y")])))
}
pub fn data_set_default_vec3(d: &ObsData, name: &str, v: &Vec3) {
    data_set_default_vec3_bytes(d, name.as_bytes(), v)
}
/// The byte-exact form of [`data_set_default_vec3`].
pub fn data_set_default_vec3_bytes(d: &ObsData, name: &[u8], v: &Vec3) {
    data_set_default_obj_bytes(
        d,
        name,
        Some(&vec_obj(&[(v.x, "x"), (v.y, "y"), (v.z, "z")])),
    )
}
pub fn data_set_default_vec4(d: &ObsData, name: &str, v: &Vec4) {
    data_set_default_vec4_bytes(d, name.as_bytes(), v)
}
/// The byte-exact form of [`data_set_default_vec4`].
pub fn data_set_default_vec4_bytes(d: &ObsData, name: &[u8], v: &Vec4) {
    data_set_default_obj_bytes(
        d,
        name,
        Some(&vec_obj(&[(v.x, "x"), (v.y, "y"), (v.z, "z"), (v.w, "w")])),
    )
}
pub fn data_set_default_quat(d: &ObsData, name: &str, v: &Quat) {
    data_set_default_quat_bytes(d, name.as_bytes(), v)
}
/// The byte-exact form of [`data_set_default_quat`].
pub fn data_set_default_quat_bytes(d: &ObsData, name: &[u8], v: &Quat) {
    data_set_default_obj_bytes(
        d,
        name,
        Some(&vec_obj(&[(v.x, "x"), (v.y, "y"), (v.z, "z"), (v.w, "w")])),
    )
}

pub fn data_set_autoselect_vec2(d: &ObsData, name: &str, v: &Vec2) {
    data_set_autoselect_vec2_bytes(d, name.as_bytes(), v)
}
/// The byte-exact form of [`data_set_autoselect_vec2`].
pub fn data_set_autoselect_vec2_bytes(d: &ObsData, name: &[u8], v: &Vec2) {
    data_set_autoselect_obj_bytes(d, name, Some(&vec_obj(&[(v.x, "x"), (v.y, "y")])))
}
pub fn data_set_autoselect_vec3(d: &ObsData, name: &str, v: &Vec3) {
    data_set_autoselect_vec3_bytes(d, name.as_bytes(), v)
}
/// The byte-exact form of [`data_set_autoselect_vec3`].
pub fn data_set_autoselect_vec3_bytes(d: &ObsData, name: &[u8], v: &Vec3) {
    data_set_autoselect_obj_bytes(
        d,
        name,
        Some(&vec_obj(&[(v.x, "x"), (v.y, "y"), (v.z, "z")])),
    )
}
pub fn data_set_autoselect_vec4(d: &ObsData, name: &str, v: &Vec4) {
    data_set_autoselect_vec4_bytes(d, name.as_bytes(), v)
}
/// The byte-exact form of [`data_set_autoselect_vec4`].
pub fn data_set_autoselect_vec4_bytes(d: &ObsData, name: &[u8], v: &Vec4) {
    data_set_autoselect_obj_bytes(
        d,
        name,
        Some(&vec_obj(&[(v.x, "x"), (v.y, "y"), (v.z, "z"), (v.w, "w")])),
    )
}
pub fn data_set_autoselect_quat(d: &ObsData, name: &str, v: &Quat) {
    data_set_autoselect_quat_bytes(d, name.as_bytes(), v)
}
/// The byte-exact form of [`data_set_autoselect_quat`].
pub fn data_set_autoselect_quat_bytes(d: &ObsData, name: &[u8], v: &Quat) {
    data_set_autoselect_obj_bytes(
        d,
        name,
        Some(&vec_obj(&[(v.x, "x"), (v.y, "y"), (v.z, "z"), (v.w, "w")])),
    )
}

/// R61: the effective object's `x`,`y` as doubles narrowed to f32;
/// missing members read as 0. Returns false and leaves `out` **untouched**
/// when there is no object value (missing item, other type, NULL object).
pub fn data_get_vec2(d: &ObsData, name: &str, out: &mut Vec2) -> bool {
    data_get_vec2_bytes(d, name.as_bytes(), out)
}
/// The byte-exact form of [`data_get_vec2`].
pub fn data_get_vec2_bytes(d: &ObsData, name: &[u8], out: &mut Vec2) -> bool {
    let Some(o) = data_get_obj_bytes(d, name) else {
        return false;
    };
    out.x = data_get_double(&o, "x") as f32;
    out.y = data_get_double(&o, "y") as f32;
    true
}
pub fn data_get_vec3(d: &ObsData, name: &str, out: &mut Vec3) -> bool {
    data_get_vec3_bytes(d, name.as_bytes(), out)
}
/// The byte-exact form of [`data_get_vec3`]: `out.w` is untouched (the C
/// vec3 has no w component).
pub fn data_get_vec3_bytes(d: &ObsData, name: &[u8], out: &mut Vec3) -> bool {
    let Some(o) = data_get_obj_bytes(d, name) else {
        return false;
    };
    out.x = data_get_double(&o, "x") as f32;
    out.y = data_get_double(&o, "y") as f32;
    out.z = data_get_double(&o, "z") as f32;
    // the C vec3 has no w component: out.w is untouched
    true
}
pub fn data_get_vec4(d: &ObsData, name: &str, out: &mut Vec4) -> bool {
    data_get_vec4_bytes(d, name.as_bytes(), out)
}
/// The byte-exact form of [`data_get_vec4`].
pub fn data_get_vec4_bytes(d: &ObsData, name: &[u8], out: &mut Vec4) -> bool {
    let Some(o) = data_get_obj_bytes(d, name) else {
        return false;
    };
    out.x = data_get_double(&o, "x") as f32;
    out.y = data_get_double(&o, "y") as f32;
    out.z = data_get_double(&o, "z") as f32;
    out.w = data_get_double(&o, "w") as f32;
    true
}
pub fn data_get_quat(d: &ObsData, name: &str, out: &mut Quat) -> bool {
    data_get_quat_bytes(d, name.as_bytes(), out)
}
/// The byte-exact form of [`data_get_quat`].
pub fn data_get_quat_bytes(d: &ObsData, name: &[u8], out: &mut Quat) -> bool {
    let Some(o) = data_get_obj_bytes(d, name) else {
        return false;
    };
    out.x = data_get_double(&o, "x") as f32;
    out.y = data_get_double(&o, "y") as f32;
    out.z = data_get_double(&o, "z") as f32;
    out.w = data_get_double(&o, "w") as f32;
    true
}

pub fn data_get_default_vec2(d: &ObsData, name: &str, out: &mut Vec2) -> bool {
    data_get_default_vec2_bytes(d, name.as_bytes(), out)
}
/// The byte-exact form of [`data_get_default_vec2`].
pub fn data_get_default_vec2_bytes(d: &ObsData, name: &[u8], out: &mut Vec2) -> bool {
    let Some(o) = data_get_default_obj_bytes(d, name) else {
        return false;
    };
    out.x = data_get_double(&o, "x") as f32;
    out.y = data_get_double(&o, "y") as f32;
    true
}
pub fn data_get_default_vec3(d: &ObsData, name: &str, out: &mut Vec3) -> bool {
    data_get_default_vec3_bytes(d, name.as_bytes(), out)
}
/// The byte-exact form of [`data_get_default_vec3`].
pub fn data_get_default_vec3_bytes(d: &ObsData, name: &[u8], out: &mut Vec3) -> bool {
    let Some(o) = data_get_default_obj_bytes(d, name) else {
        return false;
    };
    out.x = data_get_double(&o, "x") as f32;
    out.y = data_get_double(&o, "y") as f32;
    out.z = data_get_double(&o, "z") as f32;
    true
}
pub fn data_get_default_vec4(d: &ObsData, name: &str, out: &mut Vec4) -> bool {
    data_get_default_vec4_bytes(d, name.as_bytes(), out)
}
/// The byte-exact form of [`data_get_default_vec4`].
pub fn data_get_default_vec4_bytes(d: &ObsData, name: &[u8], out: &mut Vec4) -> bool {
    let Some(o) = data_get_default_obj_bytes(d, name) else {
        return false;
    };
    out.x = data_get_double(&o, "x") as f32;
    out.y = data_get_double(&o, "y") as f32;
    out.z = data_get_double(&o, "z") as f32;
    out.w = data_get_double(&o, "w") as f32;
    true
}
pub fn data_get_default_quat(d: &ObsData, name: &str, out: &mut Quat) -> bool {
    data_get_default_quat_bytes(d, name.as_bytes(), out)
}
/// The byte-exact form of [`data_get_default_quat`].
pub fn data_get_default_quat_bytes(d: &ObsData, name: &[u8], out: &mut Quat) -> bool {
    let Some(o) = data_get_default_obj_bytes(d, name) else {
        return false;
    };
    out.x = data_get_double(&o, "x") as f32;
    out.y = data_get_double(&o, "y") as f32;
    out.z = data_get_double(&o, "z") as f32;
    out.w = data_get_double(&o, "w") as f32;
    true
}

pub fn data_get_autoselect_vec2(d: &ObsData, name: &str, out: &mut Vec2) -> bool {
    data_get_autoselect_vec2_bytes(d, name.as_bytes(), out)
}
/// The byte-exact form of [`data_get_autoselect_vec2`].
pub fn data_get_autoselect_vec2_bytes(d: &ObsData, name: &[u8], out: &mut Vec2) -> bool {
    let Some(o) = data_get_autoselect_obj_bytes(d, name) else {
        return false;
    };
    out.x = data_get_double(&o, "x") as f32;
    out.y = data_get_double(&o, "y") as f32;
    true
}
pub fn data_get_autoselect_vec3(d: &ObsData, name: &str, out: &mut Vec3) -> bool {
    data_get_autoselect_vec3_bytes(d, name.as_bytes(), out)
}
/// The byte-exact form of [`data_get_autoselect_vec3`].
pub fn data_get_autoselect_vec3_bytes(d: &ObsData, name: &[u8], out: &mut Vec3) -> bool {
    let Some(o) = data_get_autoselect_obj_bytes(d, name) else {
        return false;
    };
    out.x = data_get_double(&o, "x") as f32;
    out.y = data_get_double(&o, "y") as f32;
    out.z = data_get_double(&o, "z") as f32;
    true
}
pub fn data_get_autoselect_vec4(d: &ObsData, name: &str, out: &mut Vec4) -> bool {
    data_get_autoselect_vec4_bytes(d, name.as_bytes(), out)
}
/// The byte-exact form of [`data_get_autoselect_vec4`].
pub fn data_get_autoselect_vec4_bytes(d: &ObsData, name: &[u8], out: &mut Vec4) -> bool {
    let Some(o) = data_get_autoselect_obj_bytes(d, name) else {
        return false;
    };
    out.x = data_get_double(&o, "x") as f32;
    out.y = data_get_double(&o, "y") as f32;
    out.z = data_get_double(&o, "z") as f32;
    out.w = data_get_double(&o, "w") as f32;
    true
}
pub fn data_get_autoselect_quat(d: &ObsData, name: &str, out: &mut Quat) -> bool {
    data_get_autoselect_quat_bytes(d, name.as_bytes(), out)
}
/// The byte-exact form of [`data_get_autoselect_quat`].
pub fn data_get_autoselect_quat_bytes(d: &ObsData, name: &[u8], out: &mut Quat) -> bool {
    let Some(o) = data_get_autoselect_obj_bytes(d, name) else {
        return false;
    };
    out.x = data_get_double(&o, "x") as f32;
    out.y = data_get_double(&o, "y") as f32;
    out.z = data_get_double(&o, "z") as f32;
    out.w = data_get_double(&o, "w") as f32;
    true
}

// ---------------------------------------------------------------------------
// frames-per-second helpers (R65–R66)
// ---------------------------------------------------------------------------

/// The R65 fps object (the C `make_frames_per_second`): with `None`
/// option `{numerator, denominator}` as **doubles** (in this order); with
/// `Some(option)` `{option}` (the fps is ignored).
fn fps_object(fps: (u32, u32), option: Option<&[u8]>) -> ObsData {
    let o = ObsData::create();
    match option {
        None => {
            set_layer_value(
                &o.inner,
                crate::model::Layer::User,
                b"numerator",
                Value::Dbl(fps.0 as f64),
            );
            set_layer_value(
                &o.inner,
                crate::model::Layer::User,
                b"denominator",
                Value::Dbl(fps.1 as f64),
            );
        }
        Some(s) => {
            set_layer_value(
                &o.inner,
                crate::model::Layer::User,
                b"option",
                Value::Str(s.to_vec()),
            );
        }
    }
    o
}

/// R65: stores a new object value ([`fps_object`]).
pub fn data_set_frames_per_second(d: &ObsData, name: &str, fps: (u32, u32), option: Option<&str>) {
    data_set_frames_per_second_bytes(d, name.as_bytes(), fps, option.map(|s| s.as_bytes()))
}

/// The byte-exact form of [`data_set_frames_per_second`] (the C name and
/// option are byte strings).
pub fn data_set_frames_per_second_bytes(
    d: &ObsData,
    name: &[u8],
    fps: (u32, u32),
    option: Option<&[u8]>,
) {
    data_set_obj_bytes(d, name, Some(&fps_object(fps, option)))
}

/// R65, default layer.
pub fn data_set_default_frames_per_second(
    d: &ObsData,
    name: &str,
    fps: (u32, u32),
    option: Option<&str>,
) {
    data_set_default_frames_per_second_bytes(d, name.as_bytes(), fps, option.map(|s| s.as_bytes()))
}

/// The byte-exact form of [`data_set_default_frames_per_second`].
pub fn data_set_default_frames_per_second_bytes(
    d: &ObsData,
    name: &[u8],
    fps: (u32, u32),
    option: Option<&[u8]>,
) {
    data_set_default_obj_bytes(d, name, Some(&fps_object(fps, option)))
}

/// R65, autoselect layer.
pub fn data_set_autoselect_frames_per_second(
    d: &ObsData,
    name: &str,
    fps: (u32, u32),
    option: Option<&str>,
) {
    data_set_autoselect_frames_per_second_bytes(
        d,
        name.as_bytes(),
        fps,
        option.map(|s| s.as_bytes()),
    )
}

/// The byte-exact form of [`data_set_autoselect_frames_per_second`].
pub fn data_set_autoselect_frames_per_second_bytes(
    d: &ObsData,
    name: &[u8],
    fps: (u32, u32),
    option: Option<&[u8]>,
) {
    data_set_autoselect_obj_bytes(d, name, Some(&fps_object(fps, option)))
}

/// The R66 read core over an already-retrieved fps object (the C
/// `get_frames_per_second` inline — the name/item and the
/// user/default/autoselect forms differ only in which object they read).
fn fps_get_from_obj(
    o: Option<&ObsData>,
    fps: Option<&mut (u32, u32)>,
    option: &mut FpsOption,
) -> bool {
    let Some(o) = o else {
        return false;
    };
    // C parity (obs-data.c:2079, :2104-2105): the existence check is
    // *item existence in any layer* (`obs_data_item_byname`), and the
    // value read is the *effective* value — not the user layer alone
    // (bug review round 2, finding 3: a default-layer-only fps was
    // invisible to the user-layer check).
    let opt_item = crate::model::data_find_bytes(o, b"option");
    if *option == FpsOption::Unset && opt_item.is_some() {
        *option = FpsOption::Value(data_get_string_bytes(o, b"option").unwrap_or_default());
        return true;
    }
    let Some(fps) = fps else {
        return false;
    };
    if crate::model::data_find_bytes(o, b"numerator").is_none()
        || crate::model::data_find_bytes(o, b"denominator").is_none()
    {
        return false;
    }
    let n = data_get_int(o, "numerator").clamp(0, 4_294_967_295);
    let de = data_get_int(o, "denominator").clamp(0, 4_294_967_295);
    *fps = (n as u32, de as u32);
    fps.0 != 0 && fps.1 != 0
}

/// R66: reads the effective object's fps.
///
/// - no object value: `false`, nothing touched.
/// - `option` requested (not `NotRequested`) and the object has a member
///   `option` (any type): it is stored (its `get_string`, `""` for a
///   non-string), the result is `true`, `fps` untouched.
/// - else `fps` not given: `false`.
/// - else a missing `numerator`/`denominator` member (type ignored):
///   `false`, untouched.
/// - else: both read with `get_int` (truncating), clamped to
///   `[0, 4294967295]`, stored even when the result is false; the result
///   is `numerator != 0 && denominator != 0`.
pub fn data_get_frames_per_second(
    d: &ObsData,
    name: &str,
    fps: Option<&mut (u32, u32)>,
    option: &mut FpsOption,
) -> bool {
    data_get_frames_per_second_bytes(d, name.as_bytes(), fps, option)
}

/// The byte-exact form of [`data_get_frames_per_second`].
pub fn data_get_frames_per_second_bytes(
    d: &ObsData,
    name: &[u8],
    fps: Option<&mut (u32, u32)>,
    option: &mut FpsOption,
) -> bool {
    fps_get_from_obj(data_get_obj_bytes(d, name).as_ref(), fps, option)
}

/// R66 over the default-layer object (C `obs_data_get_default_frames_per_second`).
pub fn data_get_default_frames_per_second(
    d: &ObsData,
    name: &str,
    fps: Option<&mut (u32, u32)>,
    option: &mut FpsOption,
) -> bool {
    data_get_default_frames_per_second_bytes(d, name.as_bytes(), fps, option)
}

/// The byte-exact form of [`data_get_default_frames_per_second`].
pub fn data_get_default_frames_per_second_bytes(
    d: &ObsData,
    name: &[u8],
    fps: Option<&mut (u32, u32)>,
    option: &mut FpsOption,
) -> bool {
    fps_get_from_obj(data_get_default_obj_bytes(d, name).as_ref(), fps, option)
}

/// R66 over the autoselect-layer object (C `obs_data_get_autoselect_frames_per_second`).
pub fn data_get_autoselect_frames_per_second(
    d: &ObsData,
    name: &str,
    fps: Option<&mut (u32, u32)>,
    option: &mut FpsOption,
) -> bool {
    data_get_autoselect_frames_per_second_bytes(d, name.as_bytes(), fps, option)
}

/// The byte-exact form of [`data_get_autoselect_frames_per_second`].
pub fn data_get_autoselect_frames_per_second_bytes(
    d: &ObsData,
    name: &[u8],
    fps: Option<&mut (u32, u32)>,
    option: &mut FpsOption,
) -> bool {
    fps_get_from_obj(data_get_autoselect_obj_bytes(d, name).as_ref(), fps, option)
}

// ---------------------------------------------------------------------------
// item-level typed API (R13 + item getters)
// ---------------------------------------------------------------------------

/// R13: the item-level user setters — name-based semantics applied to the
/// handle's item, never creating one; the handle follows a grown item.
pub fn data_item_set_string(it: &ObsDataItem, v: &str) {
    item_set_layer(
        &it.item,
        crate::model::Layer::User,
        Value::Str(v.as_bytes().to_vec()),
    )
}
pub fn data_item_set_int(it: &ObsDataItem, v: i64) {
    item_set_layer(&it.item, crate::model::Layer::User, Value::Int(v))
}
pub fn data_item_set_uint(it: &ObsDataItem, v: u64) {
    item_set_layer(&it.item, crate::model::Layer::User, Value::Int(v as i64))
}
pub fn data_item_set_double(it: &ObsDataItem, v: f64) {
    item_set_layer(&it.item, crate::model::Layer::User, Value::Dbl(v))
}
pub fn data_item_set_bool(it: &ObsDataItem, v: bool) {
    item_set_layer(&it.item, crate::model::Layer::User, Value::Bool(v))
}
pub fn data_item_set_obj(it: &ObsDataItem, v: Option<&ObsData>) {
    item_set_layer(
        &it.item,
        crate::model::Layer::User,
        Value::Obj(v.map(|o| o.inner.clone())),
    )
}
pub fn data_item_set_array(it: &ObsDataItem, v: Option<&ObsDataArray>) {
    item_set_layer(
        &it.item,
        crate::model::Layer::User,
        Value::Arr(v.map(|a| a.inner.clone())),
    )
}

pub fn data_item_set_default_string(it: &ObsDataItem, v: &str) {
    item_set_layer(
        &it.item,
        crate::model::Layer::Default,
        Value::Str(v.as_bytes().to_vec()),
    )
}
pub fn data_item_set_default_int(it: &ObsDataItem, v: i64) {
    item_set_layer(&it.item, crate::model::Layer::Default, Value::Int(v))
}
pub fn data_item_set_default_uint(it: &ObsDataItem, v: u64) {
    item_set_layer(&it.item, crate::model::Layer::Default, Value::Int(v as i64))
}
pub fn data_item_set_default_double(it: &ObsDataItem, v: f64) {
    item_set_layer(&it.item, crate::model::Layer::Default, Value::Dbl(v))
}
pub fn data_item_set_default_bool(it: &ObsDataItem, v: bool) {
    item_set_layer(&it.item, crate::model::Layer::Default, Value::Bool(v))
}
pub fn data_item_set_default_obj(it: &ObsDataItem, v: Option<&ObsData>) {
    item_set_layer(
        &it.item,
        crate::model::Layer::Default,
        Value::Obj(v.map(|o| o.inner.clone())),
    )
}
pub fn data_item_set_default_array(it: &ObsDataItem, v: Option<&ObsDataArray>) {
    item_set_layer(
        &it.item,
        crate::model::Layer::Default,
        Value::Arr(v.map(|a| a.inner.clone())),
    )
}

pub fn data_item_set_autoselect_string(it: &ObsDataItem, v: &str) {
    item_set_layer(
        &it.item,
        crate::model::Layer::Autoselect,
        Value::Str(v.as_bytes().to_vec()),
    )
}
pub fn data_item_set_autoselect_int(it: &ObsDataItem, v: i64) {
    item_set_layer(&it.item, crate::model::Layer::Autoselect, Value::Int(v))
}
pub fn data_item_set_autoselect_uint(it: &ObsDataItem, v: u64) {
    item_set_layer(
        &it.item,
        crate::model::Layer::Autoselect,
        Value::Int(v as i64),
    )
}
pub fn data_item_set_autoselect_double(it: &ObsDataItem, v: f64) {
    item_set_layer(&it.item, crate::model::Layer::Autoselect, Value::Dbl(v))
}
pub fn data_item_set_autoselect_bool(it: &ObsDataItem, v: bool) {
    item_set_layer(&it.item, crate::model::Layer::Autoselect, Value::Bool(v))
}
pub fn data_item_set_autoselect_obj(it: &ObsDataItem, v: Option<&ObsData>) {
    item_set_layer(
        &it.item,
        crate::model::Layer::Autoselect,
        Value::Obj(v.map(|o| o.inner.clone())),
    )
}
pub fn data_item_set_autoselect_array(it: &ObsDataItem, v: Option<&ObsDataArray>) {
    item_set_layer(
        &it.item,
        crate::model::Layer::Autoselect,
        Value::Arr(v.map(|a| a.inner.clone())),
    )
}

/// The effective value of the item the handle refers to (user, else
/// default, else autoselect — R42). The C plain item getters read the
/// first non-empty region (`get_item_data`), which is the effective value;
/// the crate's name-based getters agree (`eff_value`). The item-level
/// default/autoselect getters read their own layer (the C
/// `get_item_default_data`/`get_item_autoselect_data`).
fn item_effective(it: &ObsDataItem) -> Option<Value> {
    let b = it.item.borrow();
    crate::model::effective_value(&b).cloned()
}

/// The item-level getters: the **effective** value (user, else default, else
/// autoselect — R42; the C plain item getters read the first non-empty
/// region), zero values like the name forms.
pub fn data_item_get_string(it: &ObsDataItem) -> String {
    match item_effective(it) {
        Some(Value::Str(b)) => String::from_utf8_lossy(&b).into_owned(),
        _ => String::new(),
    }
}
pub fn data_item_get_int(it: &ObsDataItem) -> i64 {
    match item_effective(it) {
        Some(Value::Int(i)) => i,
        Some(Value::Dbl(f)) => f.trunc() as i64,
        _ => 0,
    }
}
pub fn data_item_get_uint(it: &ObsDataItem) -> u64 {
    match item_effective(it) {
        Some(Value::Int(i)) => i as u64,
        Some(Value::Dbl(f)) => f.trunc() as u64,
        _ => 0,
    }
}
pub fn data_item_get_double(it: &ObsDataItem) -> f64 {
    match item_effective(it) {
        Some(Value::Int(i)) => i as f64,
        Some(Value::Dbl(f)) => f,
        _ => 0.0,
    }
}
pub fn data_item_get_bool(it: &ObsDataItem) -> bool {
    matches!(item_effective(it), Some(Value::Bool(true)))
}
pub fn data_item_get_obj(it: &ObsDataItem) -> Option<ObsData> {
    match item_effective(it) {
        Some(Value::Obj(Some(o))) => Some(ObsData { inner: o }),
        _ => None,
    }
}
pub fn data_item_get_array(it: &ObsDataItem) -> Option<ObsDataArray> {
    match item_effective(it) {
        Some(Value::Arr(Some(a))) => Some(ObsDataArray { inner: a }),
        _ => None,
    }
}

pub fn data_item_get_default_string(it: &ObsDataItem) -> String {
    match item_layer_value(it, crate::model::Layer::Default) {
        Some(Value::Str(b)) => String::from_utf8_lossy(&b).into_owned(),
        _ => String::new(),
    }
}
pub fn data_item_get_default_int(it: &ObsDataItem) -> i64 {
    match item_layer_value(it, crate::model::Layer::Default) {
        Some(Value::Int(i)) => i,
        Some(Value::Dbl(f)) => f.trunc() as i64,
        _ => 0,
    }
}
pub fn data_item_get_default_uint(it: &ObsDataItem) -> u64 {
    match item_layer_value(it, crate::model::Layer::Default) {
        Some(Value::Int(i)) => i as u64,
        Some(Value::Dbl(f)) => f.trunc() as u64,
        _ => 0,
    }
}
pub fn data_item_get_default_double(it: &ObsDataItem) -> f64 {
    match item_layer_value(it, crate::model::Layer::Default) {
        Some(Value::Int(i)) => i as f64,
        Some(Value::Dbl(f)) => f,
        _ => 0.0,
    }
}
pub fn data_item_get_default_bool(it: &ObsDataItem) -> bool {
    matches!(
        item_layer_value(it, crate::model::Layer::Default),
        Some(Value::Bool(true))
    )
}
pub fn data_item_get_default_obj(it: &ObsDataItem) -> Option<ObsData> {
    match item_layer_value(it, crate::model::Layer::Default) {
        Some(Value::Obj(Some(o))) => Some(ObsData { inner: o }),
        _ => None,
    }
}
pub fn data_item_get_default_array(it: &ObsDataItem) -> Option<ObsDataArray> {
    match item_layer_value(it, crate::model::Layer::Default) {
        Some(Value::Arr(Some(a))) => Some(ObsDataArray { inner: a }),
        _ => None,
    }
}

pub fn data_item_get_autoselect_string(it: &ObsDataItem) -> String {
    match item_layer_value(it, crate::model::Layer::Autoselect) {
        Some(Value::Str(b)) => String::from_utf8_lossy(&b).into_owned(),
        _ => String::new(),
    }
}
pub fn data_item_get_autoselect_int(it: &ObsDataItem) -> i64 {
    match item_layer_value(it, crate::model::Layer::Autoselect) {
        Some(Value::Int(i)) => i,
        Some(Value::Dbl(f)) => f.trunc() as i64,
        _ => 0,
    }
}
pub fn data_item_get_autoselect_uint(it: &ObsDataItem) -> u64 {
    match item_layer_value(it, crate::model::Layer::Autoselect) {
        Some(Value::Int(i)) => i as u64,
        Some(Value::Dbl(f)) => f.trunc() as u64,
        _ => 0,
    }
}
pub fn data_item_get_autoselect_double(it: &ObsDataItem) -> f64 {
    match item_layer_value(it, crate::model::Layer::Autoselect) {
        Some(Value::Int(i)) => i as f64,
        Some(Value::Dbl(f)) => f,
        _ => 0.0,
    }
}
pub fn data_item_get_autoselect_bool(it: &ObsDataItem) -> bool {
    matches!(
        item_layer_value(it, crate::model::Layer::Autoselect),
        Some(Value::Bool(true))
    )
}
pub fn data_item_get_autoselect_obj(it: &ObsDataItem) -> Option<ObsData> {
    match item_layer_value(it, crate::model::Layer::Autoselect) {
        Some(Value::Obj(Some(o))) => Some(ObsData { inner: o }),
        _ => None,
    }
}
pub fn data_item_get_autoselect_array(it: &ObsDataItem) -> Option<ObsDataArray> {
    match item_layer_value(it, crate::model::Layer::Autoselect) {
        Some(Value::Arr(Some(a))) => Some(ObsDataArray { inner: a }),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// item vec/quat/fps forms
// ---------------------------------------------------------------------------

pub fn data_item_set_vec2(it: &ObsDataItem, v: &Vec2) {
    data_item_set_obj(it, Some(&vec_obj(&[(v.x, "x"), (v.y, "y")])))
}
pub fn data_item_set_vec3(it: &ObsDataItem, v: &Vec3) {
    data_item_set_obj(it, Some(&vec_obj(&[(v.x, "x"), (v.y, "y"), (v.z, "z")])))
}
pub fn data_item_set_vec4(it: &ObsDataItem, v: &Vec4) {
    data_item_set_obj(
        it,
        Some(&vec_obj(&[(v.x, "x"), (v.y, "y"), (v.z, "z"), (v.w, "w")])),
    )
}
pub fn data_item_set_quat(it: &ObsDataItem, v: &Quat) {
    data_item_set_obj(
        it,
        Some(&vec_obj(&[(v.x, "x"), (v.y, "y"), (v.z, "z"), (v.w, "w")])),
    )
}

pub fn data_item_get_vec2(it: &ObsDataItem, out: &mut Vec2) -> bool {
    let Some(o) = data_item_get_obj(it) else {
        return false;
    };
    out.x = data_get_double(&o, "x") as f32;
    out.y = data_get_double(&o, "y") as f32;
    true
}
pub fn data_item_get_vec3(it: &ObsDataItem, out: &mut Vec3) -> bool {
    let Some(o) = data_item_get_obj(it) else {
        return false;
    };
    out.x = data_get_double(&o, "x") as f32;
    out.y = data_get_double(&o, "y") as f32;
    out.z = data_get_double(&o, "z") as f32;
    true
}
pub fn data_item_get_vec4(it: &ObsDataItem, out: &mut Vec4) -> bool {
    let Some(o) = data_item_get_obj(it) else {
        return false;
    };
    out.x = data_get_double(&o, "x") as f32;
    out.y = data_get_double(&o, "y") as f32;
    out.z = data_get_double(&o, "z") as f32;
    out.w = data_get_double(&o, "w") as f32;
    true
}
pub fn data_item_get_quat(it: &ObsDataItem, out: &mut Quat) -> bool {
    let Some(o) = data_item_get_obj(it) else {
        return false;
    };
    out.x = data_get_double(&o, "x") as f32;
    out.y = data_get_double(&o, "y") as f32;
    out.z = data_get_double(&o, "z") as f32;
    out.w = data_get_double(&o, "w") as f32;
    true
}

// ---------------------------------------------------------------------------
// item-level has/unset (R24/R30 item forms — the public wrappers the FFI
// layer needs; `model::data_item_has_value`/`data_item_unset` take the
// crate-internal `Layer`)
// ---------------------------------------------------------------------------

/// R24 item form: the handle's item has a user layer (a present NULL
/// object value counts).
pub fn data_item_has_user_value(it: &ObsDataItem) -> bool {
    crate::model::data_item_has_value(it, crate::model::Layer::User)
}
/// R24 item form: the handle's item has a default layer.
pub fn data_item_has_default_value(it: &ObsDataItem) -> bool {
    crate::model::data_item_has_value(it, crate::model::Layer::Default)
}
/// R24 item form: the handle's item has an autoselect layer.
pub fn data_item_has_autoselect_value(it: &ObsDataItem) -> bool {
    crate::model::data_item_has_value(it, crate::model::Layer::Autoselect)
}

/// R30 item form: remove just the user layer of the handle's item.
pub fn data_item_unset_user_value(it: &ObsDataItem) {
    crate::model::data_item_unset(it, crate::model::Layer::User)
}
/// R30 item form: remove just the default layer of the handle's item.
pub fn data_item_unset_default_value(it: &ObsDataItem) {
    crate::model::data_item_unset(it, crate::model::Layer::Default)
}
/// R30 item form: remove just the autoselect layer of the handle's item.
pub fn data_item_unset_autoselect_value(it: &ObsDataItem) {
    crate::model::data_item_unset(it, crate::model::Layer::Autoselect)
}

// ---------------------------------------------------------------------------
// item-level frames-per-second helpers (R65–R66 item forms — the C
// `obs_data_item_*_frames_per_second` set: the same object read/write as
// the name-based forms, applied to the handle's item layers)
// ---------------------------------------------------------------------------

/// R65 item form: set the handle's item user layer to [`fps_object`].
pub fn data_item_set_frames_per_second(it: &ObsDataItem, fps: (u32, u32), option: Option<&[u8]>) {
    data_item_set_obj(it, Some(&fps_object(fps, option)))
}
/// R65 item form: the default layer.
pub fn data_item_set_default_frames_per_second(
    it: &ObsDataItem,
    fps: (u32, u32),
    option: Option<&[u8]>,
) {
    data_item_set_default_obj(it, Some(&fps_object(fps, option)))
}
/// R65 item form: the autoselect layer.
pub fn data_item_set_autoselect_frames_per_second(
    it: &ObsDataItem,
    fps: (u32, u32),
    option: Option<&[u8]>,
) {
    data_item_set_autoselect_obj(it, Some(&fps_object(fps, option)))
}

/// R66 item form: read the handle's item effective object.
pub fn data_item_get_frames_per_second(
    it: &ObsDataItem,
    fps: Option<&mut (u32, u32)>,
    option: &mut FpsOption,
) -> bool {
    fps_get_from_obj(data_item_get_obj(it).as_ref(), fps, option)
}
/// R66 item form: the item's default-layer object.
pub fn data_item_get_default_frames_per_second(
    it: &ObsDataItem,
    fps: Option<&mut (u32, u32)>,
    option: &mut FpsOption,
) -> bool {
    fps_get_from_obj(data_item_get_default_obj(it).as_ref(), fps, option)
}
/// R66 item form: the item's autoselect-layer object.
pub fn data_item_get_autoselect_frames_per_second(
    it: &ObsDataItem,
    fps: Option<&mut (u32, u32)>,
    option: &mut FpsOption,
) -> bool {
    fps_get_from_obj(data_item_get_autoselect_obj(it).as_ref(), fps, option)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        Layer, Value, data_apply, data_first, data_get_defaults, data_item_next, data_newref,
    };

    fn d() -> ObsData {
        ObsData::create()
    }

    #[test]
    fn r20_zero_values_and_type_mismatch() {
        let o = d();
        // missing name: every getter reads the zero value
        assert_eq!(data_get_string(&o, "x"), "");
        assert_eq!(data_get_int(&o, "x"), 0);
        assert_eq!(data_get_uint(&o, "x"), 0);
        assert_eq!(data_get_double(&o, "x"), 0.0);
        assert!(!data_get_bool(&o, "x"));
        assert!(data_get_obj(&o, "x").is_none());
        assert!(data_get_array(&o, "x").is_none());
        // type mismatch: zero value of the requested kind
        data_set_int(&o, "n", 42);
        assert_eq!(data_get_string(&o, "n"), "");
        assert!(!data_get_bool(&o, "n"));
        assert!(data_get_obj(&o, "n").is_none());
        data_set_string(&o, "s", "text");
        assert_eq!(data_get_int(&o, "s"), 0);
        assert_eq!(data_get_double(&o, "s"), 0.0);
    }

    #[test]
    fn r22_number_conversion() {
        let o = d();
        data_set_double(&o, "d", -2.9);
        assert_eq!(data_get_int(&o, "d"), -2, "truncates toward zero");
        data_set_double(&o, "big", 3_000_000_000.75);
        assert_eq!(data_get_int(&o, "big"), 3_000_000_000);
        data_set_int(&o, "i", 9_007_199_254_740_993);
        assert_eq!(
            data_get_double(&o, "i"),
            9_007_199_254_740_992.0,
            "round to nearest"
        );
        // D5 saturation: out-of-range and NaN
        data_set_double(&o, "inf", f64::INFINITY);
        assert_eq!(data_get_int(&o, "inf"), i64::MAX);
        data_set_double(&o, "nan", f64::NAN);
        assert_eq!(data_get_int(&o, "nan"), 0, "Rust defines NaN as i64 -> 0");
        // uint: the stored bits come back unchanged
        data_set_uint(&o, "u", u64::MAX);
        assert_eq!(data_get_uint(&o, "u"), u64::MAX);
        assert_eq!(data_get_int(&o, "u"), -1, "the same bits as i64");
        data_set_int(&o, "neg", -5);
        assert_eq!(
            data_get_uint(&o, "neg"),
            u64::MAX - 4,
            "two's-complement bits"
        );
    }

    #[test]
    fn r10_type_change_replaces() {
        let o = d();
        data_set_string(&o, "a", "s");
        data_set_int(&o, "a", 7);
        assert_eq!(data_get_int(&o, "a"), 7);
        assert_eq!(data_get_string(&o, "a"), "");
        // only one item exists
        assert_eq!(crate::model::data_count(&o), 1);
    }

    #[test]
    fn r26_present_null_object() {
        let o = d();
        data_set_obj(&o, "n", None);
        assert!(data_has_user_value(&o, "n"), "a present NULL counts");
        assert!(data_get_obj(&o, "n").is_none());
        // no fallback to a default
        let child = d();
        data_set_default_obj(&o, "n", Some(&child));
        assert!(
            data_get_obj(&o, "n").is_none(),
            "the user NULL wins over the default"
        );
        assert!(data_get_default_obj(&o, "n").is_some());
        // arrays likewise
        data_set_array(&o, "a", None);
        assert!(data_has_user_value(&o, "a"));
        assert!(data_get_array(&o, "a").is_none());
    }

    #[test]
    fn r02_get_obj_returns_new_reference() {
        let o = d();
        let child = d();
        data_set_obj(&o, "c", Some(&child));
        assert_eq!(child.refcount(), 2); // caller + stored
        let got = data_get_obj(&o, "c").expect("new reference");
        assert_eq!(child.refcount(), 3); // caller + stored + the getter's result
        drop(got);
        assert_eq!(child.refcount(), 2);
    }

    #[test]
    fn r11_default_type_check() {
        let o = d();
        data_set_string(&o, "a", "s");
        data_set_default_int(&o, "a", 7); // ignored: type differs
        assert_eq!(data_get_default_int(&o, "a"), 0);
        assert!(!data_has_default_value(&o, "a"));
        data_set_default_string(&o, "a", "d");
        assert_eq!(data_get_default_string(&o, "a"), "d");
        // a fresh item gets the default
        data_set_default_int(&o, "b", 3);
        assert_eq!(data_get_default_int(&o, "b"), 3);
        assert!(!data_has_user_value(&o, "b"));
        assert_eq!(data_get_int(&o, "b"), 3, "the plain getter falls back");
    }

    #[test]
    fn r12_autoselect_layer() {
        let o = d();
        data_set_autoselect_string(&o, "a", "as");
        assert_eq!(data_get_autoselect_string(&o, "a"), "as");
        assert_eq!(
            data_get_string(&o, "a"),
            "as",
            "the effective value falls through"
        );
        data_set_autoselect_int(&o, "a", 5); // overwrites the type (R12)
        assert_eq!(data_get_int(&o, "a"), 5);
        assert_eq!(data_get_autoselect_string(&o, "a"), "");
    }

    #[test]
    fn r30_unset_layers_independently() {
        let o = d();
        data_set_string(&o, "a", "u");
        data_set_default_string(&o, "a", "d");
        data_set_autoselect_string(&o, "a", "x");
        data_unset_user_value(&o, "a");
        assert_eq!(data_get_string(&o, "a"), "d");
        assert!(!data_has_user_value(&o, "a"));
        data_unset_default_value(&o, "a");
        assert_eq!(data_get_string(&o, "a"), "x");
        data_unset_autoselect_value(&o, "a");
        assert_eq!(
            data_get_string(&o, "a"),
            "",
            "a shell reads as the zero value"
        );
        assert!(crate::model::data_count(&o) == 1, "the shell stays");
    }

    #[test]
    fn r60_r61_vec_quat() {
        let o = d();
        let v2 = Vec2 { x: 1.5, y: -2.25 };
        data_set_vec2(&o, "v", &v2);
        let mut out = Vec2 { x: 7.0, y: 7.0 };
        assert!(data_get_vec2(&o, "v", &mut out));
        assert_eq!(out, v2, "f32 values survive the double round trip");
        // stored as doubles in member order x, y
        let obj = data_get_obj(&o, "v").unwrap();
        assert_eq!(data_get_double(&obj, "x"), 1.5);
        assert_eq!(data_get_double(&obj, "y"), -2.25);
        assert_eq!(crate::model::data_count(&obj), 2);
        // no object value: untouched
        let mut untouched = Vec2 { x: 7.0, y: 7.0 };
        data_set_int(&o, "i", 1);
        assert!(!data_get_vec2(&o, "i", &mut untouched));
        assert_eq!(untouched, Vec2 { x: 7.0, y: 7.0 });
        data_set_obj(&o, "nul", None);
        assert!(
            !data_get_vec2(&o, "nul", &mut untouched),
            "a NULL object leaves it untouched"
        );
        // missing members read as 0; int members convert
        let m = d();
        data_set_int(&m, "x", 3);
        data_set_obj(&o, "m", Some(&m));
        let mut mout = Vec2 { x: 7.0, y: 7.0 };
        assert!(data_get_vec2(&o, "m", &mut mout));
        assert_eq!(mout, Vec2 { x: 3.0, y: 0.0 });
        // vec3/vec4/quat (the C vec3 has no w: it stays 7)
        let v3 = Vec3 {
            x: 1.0,
            y: 2.0,
            z: 3.0,
            w: 0.0,
        };
        data_set_vec3(&o, "v3", &v3);
        let mut v3o = Vec3 {
            x: 7.0,
            y: 7.0,
            z: 7.0,
            w: 7.0,
        };
        assert!(data_get_vec3(&o, "v3", &mut v3o));
        assert_eq!((v3o.x, v3o.y, v3o.z), (1.0, 2.0, 3.0));
        assert_eq!(v3o.w, 7.0, "w is not a C vec3 component");
        let q = Quat {
            x: 0.0,
            y: 0.0,
            z: 0.3,
            w: 0.4,
        };
        data_set_quat(&o, "q", &q);
        let mut qo = Quat {
            x: 7.0,
            y: 7.0,
            z: 7.0,
            w: 7.0,
        };
        assert!(data_get_quat(&o, "q", &mut qo));
        assert_eq!(qo, q);
        // the default layer form
        let v4 = Vec4 {
            x: 1.0,
            y: 2.0,
            z: 3.0,
            w: 4.0,
        };
        data_set_default_vec4(&o, "v4", &v4);
        let mut v4o = Vec4 {
            x: 7.0,
            y: 7.0,
            z: 7.0,
            w: 7.0,
        };
        assert!(crate::api::data_get_default_vec4(&o, "v4", &mut v4o));
        assert_eq!(v4o, v4);
    }

    #[test]
    fn r65_r66_frames_per_second() {
        let o = d();
        data_set_frames_per_second(&o, "fps", (60, 1), None);
        let mut fps = (7, 7);
        let mut opt = FpsOption::NotRequested;
        assert!(data_get_frames_per_second(
            &o,
            "fps",
            Some(&mut fps),
            &mut opt
        ));
        assert_eq!(fps, (60, 1));
        assert_eq!(opt, FpsOption::NotRequested);
        // zero numerator: stored, result false
        data_set_frames_per_second(&o, "z", (0, 1), None);
        let mut f2 = (7, 7);
        let mut oz = FpsOption::Unset;
        assert!(!data_get_frames_per_second(&o, "z", Some(&mut f2), &mut oz));
        // the clamp to [0, 4294967295]
        let c = d();
        let sub = d();
        crate::model::set_layer_value(&sub.inner, Layer::User, b"numerator", Value::Dbl(-5.9));
        crate::model::set_layer_value(&sub.inner, Layer::User, b"denominator", Value::Dbl(5e12));
        data_set_obj(&c, "c", Some(&sub));
        let mut fc = (7, 7);
        let mut oc = FpsOption::Unset;
        assert!(
            !data_get_frames_per_second(&c, "c", Some(&mut fc), &mut oc),
            "a clamped-to-zero numerator is not a valid fps"
        );
        assert_eq!(
            fc,
            (0, 4_294_967_295),
            "the clamped values are stored even when the result is false"
        );
        // the option member wins (any type -> its get_string)
        let s = d();
        let sub = d();
        crate::model::set_layer_value(
            &sub.inner,
            Layer::User,
            b"option",
            Value::Str(b"fast".to_vec()),
        );
        data_set_obj(&s, "o", Some(&sub));
        let mut fo = (7, 7);
        let mut opt = FpsOption::Unset;
        assert!(data_get_frames_per_second(&s, "o", Some(&mut fo), &mut opt));
        assert!(matches!(opt, FpsOption::Value(ref s) if s.as_slice() == b"fast"));
        assert_eq!(fo, (7, 7), "fps untouched when the option is stored");
        // no object at all: false, untouched
        let mut fnu = (7, 7);
        let mut opt2 = FpsOption::Unset;
        assert!(!data_get_frames_per_second(
            &o,
            "none",
            Some(&mut fnu),
            &mut opt2
        ));
        assert_eq!(fnu, (7, 7));
        assert_eq!(opt2, FpsOption::Unset);
        // missing members: false
        let m = d();
        let sub = d();
        crate::model::set_layer_value(&sub.inner, Layer::User, b"numerator", Value::Dbl(30.0));
        data_set_obj(&m, "m", Some(&sub));
        let mut fm = (7, 7);
        let mut om = FpsOption::Unset;
        assert!(!data_get_frames_per_second(&m, "m", Some(&mut fm), &mut om));
        assert_eq!(fm, (7, 7));
        // fps = NULL (None): false unless the option answered
        let mut on = FpsOption::Unset;
        assert!(!data_get_frames_per_second(&o, "fps", None, &mut on));
        // bug review round 2, finding 3: the existence check is *item
        // existence in any layer* (C parity, obs-data.c:2079/:2104) —
        // a default-layer-only fps must be visible, not just a
        // user-layer one.
        let dl = d();
        let sub = d();
        crate::model::set_layer_value(
            &sub.inner,
            crate::model::Layer::Default,
            b"numerator",
            Value::Dbl(30.0),
        );
        crate::model::set_layer_value(
            &sub.inner,
            crate::model::Layer::Default,
            b"denominator",
            Value::Dbl(1.0),
        );
        data_set_obj(&dl, "dl", Some(&sub));
        let mut fd = (7, 7);
        let mut od = FpsOption::Unset;
        assert!(
            data_get_frames_per_second(&dl, "dl", Some(&mut fd), &mut od),
            "a default-layer-only fps is visible (item existence, not user layer)"
        );
        assert_eq!(fd, (30, 1));
        // the option member is also found in any layer
        let ol = d();
        let sub = d();
        crate::model::set_layer_value(
            &sub.inner,
            crate::model::Layer::Default,
            b"option",
            Value::Str(b"slow".to_vec()),
        );
        data_set_obj(&ol, "ol", Some(&sub));
        let mut fo2 = (7, 7);
        let mut oo = FpsOption::Unset;
        assert!(data_get_frames_per_second(
            &ol,
            "ol",
            Some(&mut fo2),
            &mut oo
        ));
        assert!(matches!(oo, FpsOption::Value(ref s) if s.as_slice() == b"slow"));
        assert_eq!(fo2, (7, 7), "fps untouched when the option is stored");
    }

    #[test]
    fn item_typed_api() {
        let o = d();
        data_set_string(&o, "a", "s");
        let it = crate::model::data_item_byname(&o, "a").unwrap();
        assert_eq!(data_item_get_string(&it), "s");
        data_item_set_int(&it, 7); // R13: the type changes, the item stays
        assert_eq!(data_item_get_int(&it), 7);
        assert_eq!(data_get_int(&o, "a"), 7);
        assert!(crate::model::data_count(&o) == 1);
        // default layer through the item (R11 type check applies)
        data_item_set_default_string(&it, "d"); // ignored: the item is a number now
        assert_eq!(data_item_get_default_int(&it), 0);
        data_item_set_default_int(&it, 9);
        assert_eq!(data_item_get_default_int(&it), 9);
        // vec through the item
        let v = Vec3 {
            x: 1.0,
            y: 2.0,
            z: 3.0,
            w: 0.0,
        };
        data_item_set_vec3(&it, &v);
        let mut vo = Vec3 {
            x: 7.0,
            y: 7.0,
            z: 7.0,
            w: 7.0,
        };
        assert!(data_item_get_vec3(&it, &mut vo));
        assert_eq!((vo.x, vo.y, vo.z), (1.0, 2.0, 3.0));
        // a grow keeps the handle on the (now last) item
        let b = d();
        data_set_string(&b, "one", "x");
        data_set_string(&b, "two", "y");
        let h = crate::model::data_item_byname(&b, "one").unwrap();
        data_item_set_string(&h, &"z".repeat(40)); // grows: item moves to the end
        let first = data_first(&b).unwrap();
        assert_eq!(crate::model::data_item_get_name(&first), "two");
        assert_eq!(data_item_get_string(&h), "z".repeat(40));
        let _ = data_item_next(&mut Some(first));
    }

    #[test]
    fn apply_and_defaults_roundtrip() {
        let src = d();
        data_set_string(&src, "a", "b");
        data_set_default_int(&src, "a", 2);
        let dst = d();
        data_apply(&dst, &src);
        assert_eq!(data_get_string(&dst, "a"), "b");
        assert!(
            !data_has_default_value(&dst, "a"),
            "defaults are not applied"
        );
        let defs = data_get_defaults(&src);
        // R33 reads the default layers: the int default was ignored by
        // R11 (the item is a string), so the string default is the zero value
        assert_eq!(data_get_string(&defs, "a"), "");
        assert!(
            !data_has_default_value(&defs, "a"),
            "the result carries user values only"
        );
        // a number item with a default reads that default
        let src2 = d();
        data_set_int(&src2, "i", 1);
        data_set_default_int(&src2, "i", 2);
        let defs2 = data_get_defaults(&src2);
        assert_eq!(data_get_int(&defs2, "i"), 2);
        let _ = data_newref(Some(&dst));
    }

    // P1-25.6: the public item has/unset wrappers (the C `obs_data_item_has_*`
    // / `obs_data_item_unset_*` surface — S-014 R24/R30 item forms).
    #[test]
    fn r24_r30_item_has_unset_wrappers() {
        let o = d();
        data_set_string(&o, "k", "u");
        data_set_default_int(&o, "k", 1); // ignored: the item is a string (R11)
        data_set_autoselect_bool(&o, "k2", true);
        let it = crate::model::data_item_byname(&o, "k").expect("item");
        assert!(data_item_has_user_value(&it));
        assert!(!data_item_has_default_value(&it));
        assert!(!data_item_has_autoselect_value(&it));
        data_item_unset_user_value(&it);
        assert!(!data_item_has_user_value(&it));
        data_set_string(&o, "k", "u2");
        let it = crate::model::data_item_byname(&o, "k").expect("item");
        data_item_unset_user_value(&it);
        assert!(
            crate::model::data_find(&o, "k").is_some(),
            "the shell stays (R30)"
        );
        let it2 = crate::model::data_item_byname(&o, "k2").expect("item2");
        assert!(data_item_has_autoselect_value(&it2));
        data_item_unset_autoselect_value(&it2);
        assert!(!data_item_has_autoselect_value(&it2));
        // a NULL-handle-free item: has/unset on a missing name are the
        // name-based no-ops (the item form takes no name)
        let it3 = crate::model::data_item_byname(&o, "nosuch");
        assert!(it3.is_none());
    }

    // P1-25.6: the fps default/autoselect name getters + the item fps set
    // (the C `obs_data_get_default/autoselect_frames_per_second` and
    // `obs_data_item_*_frames_per_second` surface — S-014 R65–R66).
    #[test]
    fn r65_r66_layer_and_item_fps_forms() {
        let o = d();
        data_set_default_frames_per_second(&o, "d", (60, 1), None);
        data_set_autoselect_frames_per_second(&o, "a", (24, 1), None);
        let mut f = (7, 7);
        let mut opt = FpsOption::Unset;
        assert!(data_get_default_frames_per_second(
            &o,
            "d",
            Some(&mut f),
            &mut opt
        ));
        assert_eq!(f, (60, 1));
        assert_eq!(opt, FpsOption::Unset);
        // the effective getter sees the default too (no user layer)
        let mut f2 = (7, 7);
        assert!(data_get_frames_per_second(
            &o,
            "d",
            Some(&mut f2),
            &mut FpsOption::NotRequested
        ));
        assert_eq!(f2, (60, 1));
        let mut f3 = (7, 7);
        assert!(data_get_autoselect_frames_per_second(
            &o,
            "a",
            Some(&mut f3),
            &mut FpsOption::NotRequested
        ));
        assert_eq!(f3, (24, 1));
        // a user value wins over the default (R42)
        data_set_frames_per_second(&o, "d", (30, 1), None);
        let mut f4 = (7, 7);
        assert!(data_get_frames_per_second(
            &o,
            "d",
            Some(&mut f4),
            &mut FpsOption::NotRequested
        ));
        assert_eq!(f4, (30, 1));
        // the default getter still reads the default layer
        let mut f5 = (7, 7);
        assert!(data_get_default_frames_per_second(
            &o,
            "d",
            Some(&mut f5),
            &mut FpsOption::NotRequested
        ));
        assert_eq!(f5, (60, 1));
        // option forms
        data_set_default_frames_per_second(&o, "d2", (0, 0), Some("none"));
        let mut opt2 = FpsOption::Unset;
        assert!(data_get_default_frames_per_second(
            &o, "d2", None, &mut opt2
        ));
        assert_eq!(opt2, FpsOption::Value(b"none".to_vec()));

        // the item forms: set/get through a held handle, all three layers
        let it = crate::model::data_item_byname(&o, "d").expect("item");
        data_item_set_frames_per_second(&it, (25, 1), None);
        let mut fi = (7, 7);
        assert!(data_item_get_frames_per_second(
            &it,
            Some(&mut fi),
            &mut FpsOption::NotRequested
        ));
        assert_eq!(fi, (25, 1));
        data_item_set_default_frames_per_second(&it, (50, 1), None);
        let mut fid = (7, 7);
        assert!(data_item_get_default_frames_per_second(
            &it,
            Some(&mut fid),
            &mut FpsOption::NotRequested
        ));
        assert_eq!(fid, (50, 1));
        data_item_set_autoselect_frames_per_second(&it, (1, 1), Some(b"x"));
        let mut fia = (7, 7);
        let mut opti = FpsOption::Unset;
        assert!(data_item_get_autoselect_frames_per_second(
            &it,
            Some(&mut fia),
            &mut opti
        ));
        assert_eq!(opti, FpsOption::Value(b"x".to_vec()));
        // the item's effective read sees the user layer (25/1)
        let mut fie = (7, 7);
        assert!(data_item_get_frames_per_second(
            &it,
            Some(&mut fie),
            &mut FpsOption::NotRequested
        ));
        assert_eq!(fie, (25, 1));
    }

    // Swap-gate regression (vector 08-item-api, S-014 R42): the plain item
    // getters read the EFFECTIVE value (user, else default, else
    // autoselect — the C `get_item_data` reads the first non-empty region);
    // the port read the user layer only and diverged in swap mode.
    #[test]
    fn item_getters_read_the_effective_value() {
        let o = d();
        data_set_bool(&o, "k", true);
        data_set_default_bool(&o, "k", false);
        data_set_autoselect_bool(&o, "k", true);
        let it = crate::model::data_item_byname(&o, "k").expect("item");
        assert!(data_item_get_bool(&it), "the user layer wins");
        data_item_unset_user_value(&it);
        assert!(!data_item_get_bool(&it), "the default layer (false)");
        data_item_unset_default_value(&it);
        assert!(
            data_item_get_bool(&it),
            "the autoselect layer (true) — the 08 vector's divergence"
        );
        // the same for the other kinds
        data_set_string(&o, "s", "u");
        data_set_default_string(&o, "s", "d");
        let it2 = crate::model::data_item_byname(&o, "s").expect("item2");
        assert_eq!(data_item_get_string(&it2), "u");
        data_item_unset_user_value(&it2);
        assert_eq!(data_item_get_string(&it2), "d");
        data_set_int(&o, "i", 1);
        data_set_default_double(&o, "i", 2.5);
        let it3 = crate::model::data_item_byname(&o, "i").expect("item3");
        assert_eq!(data_item_get_int(&it3), 1);
        data_item_unset_user_value(&it3);
        assert_eq!(data_item_get_double(&it3), 2.5, "the default double");
        // obj/array
        let child = d();
        data_set_obj(&o, "ob", Some(&child));
        let it4 = crate::model::data_item_byname(&o, "ob").expect("item4");
        assert!(data_item_get_obj(&it4).is_some());
        data_item_unset_user_value(&it4);
        assert!(data_item_get_obj(&it4).is_none(), "no default object");
        let ar = ObsDataArray::create();
        data_set_array(&o, "ar", Some(&ar));
        let it5 = crate::model::data_item_byname(&o, "ar").expect("item5");
        assert!(data_item_get_array(&it5).is_some());
    }

    // The byte-exact forms (S-014 §3.1 / Q5 — the 12-json-write `bad`
    // object shape): invalid UTF-8 names/values round-trip as raw bytes and
    // the JSON writer omits the members (Q5).
    #[test]
    fn byte_exact_set_get_roundtrip_and_q5() {
        let o = d();
        data_set_int(&o, "a", 1);
        data_set_string_bytes(&o, b"badval", b"\xff");
        data_set_int_bytes(&o, b"k\xff", 1);
        assert_eq!(data_get_string_bytes(&o, b"badval").unwrap(), b"\xff");
        assert!(crate::model::data_find_bytes(&o, b"k\xff").is_some());
        assert!(data_get_string_bytes(&o, b"nosuch").is_none());
        // the JSON writer omits the invalid members (Q5) — only "a" survives
        assert_eq!(crate::io::data_get_json(&o), "{\"a\":1}");
        // the &str API reads them lossily
        assert_eq!(data_get_string(&o, "badval"), "\u{fffd}");
        // the item forms
        let it = crate::model::data_item_byname(&o, "badval").expect("item");
        assert_eq!(data_item_get_string_bytes(&it).unwrap(), b"\xff");
        data_item_set_string_bytes(&it, b"\xe2\x82");
        assert_eq!(data_item_get_string_bytes(&it).unwrap(), b"\xe2\x82");
        assert_eq!(data_item_get_name_bytes(&it), b"badval");
        // the default/autoselect layers
        data_set_default_string_bytes(&o, b"dv", b"\xc0\x80");
        assert_eq!(
            data_get_default_string_bytes(&o, b"dv").unwrap(),
            b"\xc0\x80"
        );
        data_set_autoselect_string_bytes(&o, b"av", b"\xed\xa0\x80");
        assert_eq!(
            data_get_autoselect_string_bytes(&o, b"av").unwrap(),
            b"\xed\xa0\x80"
        );
        let it2 = crate::model::data_item_byname(&o, "dv").expect("item2");
        assert_eq!(
            data_item_get_default_string_bytes(&it2).unwrap(),
            b"\xc0\x80"
        );
        assert_eq!(
            data_item_get_string_bytes(&it2).unwrap(),
            b"\xc0\x80",
            "the effective getter falls back to the default layer (R42)"
        );
        let it3 = crate::model::data_item_byname(&o, "av").expect("item3");
        assert_eq!(
            data_item_get_autoselect_string_bytes(&it3).unwrap(),
            b"\xed\xa0\x80"
        );
    }
}
