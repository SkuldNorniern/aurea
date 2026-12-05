//! The only file that names the `jni` crate: the Activity and the host view, calls into the
//! Activity with plain Rust values, and what the `Java_*` entries take and read. Moving off the
//! crate rewrites this file alone.

use std::ffi::c_void;
use std::sync::Mutex;

pub(super) use jni::JNIEnv;
use jni::JavaVM;
use jni::objects::{GlobalRef, JByteArray, JLongArray, JValue, JValueOwned};
pub(super) use jni::objects::{JClass, JFloatArray, JObject, JObjectArray, JString};
pub(super) use jni::sys::{
    JNI_FALSE, JNI_TRUE, JNI_VERSION_1_6, jboolean, jdouble, jfloat, jint, jlong,
};

/// The Activity, for calling it from any thread.
static ACTIVITY: Mutex<Option<(JavaVM, GlobalRef)>> = Mutex::new(None);
/// The view the drawn UI fills, which TalkBack reads through its accessibility delegate.
#[cfg(feature = "accessibility")]
static HOST_VIEW: Mutex<Option<(JavaVM, GlobalRef)>> = Mutex::new(None);

/// One argument of a call into the Activity.
#[derive(Clone, Copy)]
pub(super) enum Arg<'a> {
    Bool(bool),
    Int(i32),
    Long(i64),
    Float(f32),
    /// A `String`.
    Text(&'a str),
    /// A `String[]`.
    Texts(&'a [&'a str]),
    /// A `byte[]`.
    Bytes(&'a [u8]),
}

/// Keeps `activity` for later calls. Gives the VM's pointer, `None` when it is not kept.
pub(super) fn set_activity(
    env: &JNIEnv<'_>,
    activity: &JObject<'_>,
) -> Option<(*mut c_void, *mut c_void)> {
    if activity.is_null() {
        return None;
    }
    let vm = env.get_java_vm().ok()?;
    let raw = (
        vm.get_java_vm_pointer().cast::<c_void>(),
        activity.as_raw().cast::<c_void>(),
    );
    let global = env.new_global_ref(activity).ok()?;
    *ACTIVITY.lock().ok()? = Some((vm, global));
    Some(raw)
}

/// Lets the Activity go, once it is finished.
pub(super) fn forget_activity() {
    if let Ok(mut activity) = ACTIVITY.lock() {
        *activity = None;
    }
}

/// Keeps the host view for the accessibility bridge. False when it is not kept.
#[cfg(feature = "accessibility")]
pub(super) fn set_host_view(env: &JNIEnv<'_>, view: &JObject<'_>) -> bool {
    let (Ok(vm), Ok(view)) = (env.get_java_vm(), env.new_global_ref(view)) else {
        return false;
    };
    HOST_VIEW
        .lock()
        .map(|mut slot| *slot = Some((vm, view)))
        .is_ok()
}

/// Runs `call` with the host view, if it is up. accesskit takes the `jni` types itself.
#[cfg(feature = "accessibility")]
pub(crate) fn with_host_view<R>(
    call: impl FnOnce(&mut JNIEnv<'_>, &JObject<'_>) -> R,
) -> Option<R> {
    with_global(&HOST_VIEW, call)
}

/// Calls `name` on the Activity; true when the call went through.
pub(super) fn call(name: &str, signature: &str, args: &[Arg<'_>]) -> bool {
    invoke(name, signature, args, |_, _| Some(())).is_some()
}

/// Calls a `boolean` method; false when it fails.
pub(super) fn call_bool(name: &str, signature: &str, args: &[Arg<'_>]) -> bool {
    invoke(name, signature, args, |_, v| v.z().ok()).unwrap_or(false)
}

/// Calls a `float` method.
pub(super) fn call_float(name: &str, signature: &str, args: &[Arg<'_>]) -> Option<f32> {
    invoke(name, signature, args, |_, v| v.f().ok())
}

/// Calls a `String` method; `None` for null too.
pub(super) fn call_text(name: &str, signature: &str, args: &[Arg<'_>]) -> Option<String> {
    invoke(name, signature, args, |env, v| {
        let text = v.l().ok()?;
        (!text.is_null()).then(|| text_of(env, &JString::from(text)))?
    })
}

/// Calls a `byte[]` method; `None` for null too.
pub(super) fn call_bytes(name: &str, signature: &str, args: &[Arg<'_>]) -> Option<Vec<u8>> {
    invoke(name, signature, args, |env, v| {
        let bytes = v.l().ok()?;
        if bytes.is_null() {
            return None;
        }
        env.convert_byte_array(JByteArray::from(bytes)).ok()
    })
}

/// Calls a `long[]` method that answers `N` values.
pub(super) fn call_longs<const N: usize>(name: &str, signature: &str) -> Option<[i64; N]> {
    invoke(name, signature, &[], |env, v| {
        let array = JLongArray::from(v.l().ok()?);
        let mut values = [0; N];
        env.get_long_array_region(&array, 0, &mut values).ok()?;
        Some(values)
    })
}

/// The absolute path of the `java.io.File` the Activity's `getter` answers.
pub(super) fn call_file(getter: &str) -> Option<String> {
    invoke(getter, "()Ljava/io/File;", &[], |env, v| {
        let file = v.l().ok()?;
        let path = env
            .call_method(&file, "getAbsolutePath", "()Ljava/lang/String;", &[])
            .and_then(|v| v.l())
            .ok()?;
        text_of(env, &JString::from(path))
    })
}

/// A Java `String` as Rust's.
pub(super) fn text_of(env: &mut JNIEnv<'_>, text: &JString<'_>) -> Option<String> {
    env.get_string(text).ok().map(String::from)
}

/// A Java `String[]`, skipping what cannot be read.
pub(super) fn texts_of(env: &mut JNIEnv<'_>, texts: &JObjectArray<'_>) -> Vec<String> {
    let len = env.get_array_length(texts).unwrap_or(0);
    (0..len)
        .filter_map(|i| {
            let text = env.get_object_array_element(texts, i).ok()?;
            text_of(env, &JString::from(text))
        })
        .collect()
}

/// Fills the front of `out` from a Java `float[]`, as much as both hold. The count read, or
/// `None` when it cannot be read.
pub(super) fn floats_of(
    env: &JNIEnv<'_>,
    floats: &JFloatArray<'_>,
    out: &mut [f32],
) -> Option<usize> {
    if floats.is_null() {
        return None;
    }
    let len = usize::try_from(env.get_array_length(floats).ok()?)
        .unwrap_or(0)
        .min(out.len());
    env.get_float_array_region(floats, 0, &mut out[..len])
        .ok()?;
    Some(len)
}

/// The raw env and object, for the NDK calls that take them.
pub(super) fn raw(env: &JNIEnv<'_>, object: &JObject<'_>) -> (*mut c_void, *mut c_void) {
    (env.get_raw().cast(), object.as_raw().cast())
}

/// Calls `name` on the Activity with `args`, then `read` with what it answered.
fn invoke<R>(
    name: &str,
    signature: &str,
    args: &[Arg<'_>],
    read: impl FnOnce(&mut JNIEnv<'_>, JValueOwned<'_>) -> Option<R>,
) -> Option<R> {
    with_global(&ACTIVITY, |env, activity| {
        // the objects first, so the values can borrow them
        let mut held = Vec::new();
        for arg in args {
            held.push(match *arg {
                Arg::Text(text) => Some(JObject::from(env.new_string(text).ok()?)),
                Arg::Texts(texts) => Some(string_array(env, texts)?),
                Arg::Bytes(bytes) => Some(JObject::from(env.byte_array_from_slice(bytes).ok()?)),
                _ => None,
            });
        }
        let null = JObject::null();
        let values: Vec<JValue<'_, '_>> = args
            .iter()
            .zip(&held)
            .map(|(arg, object)| match (*arg, object) {
                (Arg::Bool(b), _) => JValue::Bool(u8::from(b)),
                (Arg::Int(n), _) => JValue::Int(n),
                (Arg::Long(n), _) => JValue::Long(n),
                (Arg::Float(f), _) => JValue::Float(f),
                (_, Some(object)) => JValue::Object(object),
                (_, None) => JValue::Object(&null),
            })
            .collect();
        let answer = env.call_method(activity, name, signature, &values).ok()?;
        read(env, answer)
    })
    .flatten()
}

fn string_array<'local>(env: &mut JNIEnv<'local>, entries: &[&str]) -> Option<JObject<'local>> {
    let len = i32::try_from(entries.len()).unwrap_or(i32::MAX);
    let list = env
        .new_object_array(len, "java/lang/String", JObject::null())
        .ok()?;
    for (i, entry) in (0..len).zip(entries) {
        let text = env.new_string(entry).ok()?;
        env.set_object_array_element(&list, i, text).ok()?;
    }
    Some(list.into())
}

fn with_global<R>(
    slot: &Mutex<Option<(JavaVM, GlobalRef)>>,
    call: impl FnOnce(&mut JNIEnv<'_>, &JObject<'_>) -> R,
) -> Option<R> {
    let held = slot.lock().ok()?;
    let (vm, object) = held.as_ref()?;
    // detached again when done, so short-lived threads (wakes) leave nothing behind.
    let mut env = vm.attach_current_thread().ok()?;
    let out = call(&mut env, object.as_obj());
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
    Some(out)
}
