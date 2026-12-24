//! JNI surface of the engine: `com.local.inhousenotes.core.NativeCore` (docs/native/CONTRACTS.md §3).
//!
//! An engine belongs to the thread that created it: it lives in a map of that thread, so a call from another thread, a
//! call after `destroy` or a call from inside one of the engine's own callbacks finds nothing and does nothing. What any
//! thread may call (`complete`, `message`, `imageLoaded`) goes through [`Remote`]s, which may outlive their engine.

use ihn_native::engine::{media, Engine, Options, Remote};
use ihn_native::platform::Platform;
use ihn_native::ui::Viewport;
use jni::objects::{GlobalRef, JByteArray, JByteBuffer, JMethodID, JObject, JString, JValue};
use jni::signature::{Primitive, ReturnType};
use jni::sys::{jboolean, jbyteArray, jdouble, jfloat, jint, jlong, jobject, jstring};
use jni::{JNIEnv, JavaVM};
use std::cell::RefCell;
use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, RwLock};

thread_local!(static ENGINES: RefCell<HashMap<jlong, Engine>> = RefCell::default());
static REMOTES: RwLock<Option<HashMap<jlong, Remote>>> = RwLock::new(None);
static NEXT: AtomicI64 = AtomicI64::new(1);

/// The Kotlin side. Its methods are looked up once: threads made in Rust have no class loader of the app.
struct Java {
    vm: JavaVM,
    target: GlobalRef,
    wake: JMethodID,
    request: JMethodID,
    intl: JMethodID,
    log: JMethodID,
}

impl Java {
    fn new(env: &mut JNIEnv, platform: &JObject) -> jni::errors::Result<Java> {
        let class = env.get_object_class(platform)?;
        Ok(Java {
            vm: env.get_java_vm()?,
            target: env.new_global_ref(platform)?,
            wake: env.get_method_id(&class, "wake", "()V")?,
            request: env.get_method_id(&class, "request", "(II[B)V")?,
            intl: env.get_method_id(&class, "intl", "(ILjava/lang/String;)Ljava/lang/String;")?,
            log: env.get_method_id(&class, "log", "(ILjava/lang/String;)V")?,
        })
    }

    /// Runs `call` on this thread, attached to the VM until the thread ends. A Java exception ends the call only.
    fn with<T>(&self, call: impl FnOnce(&mut JNIEnv) -> jni::errors::Result<T>) -> Option<T> {
        let mut env = self.vm.attach_current_thread_permanently().ok()?;
        // Nothing may be called while an exception of the caller is pending.
        if env.exception_check().unwrap_or(true) {
            return None;
        }
        // These threads may never return to Java: the frame frees the local references.
        let result = env.with_local_frame(8, |env| call(env));
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_describe();
            let _ = env.exception_clear();
        }
        result.ok()
    }
}

const VOID: ReturnType = ReturnType::Primitive(Primitive::Void);

// SAFETY (all four): the method ids were made for exactly these signatures and the class of `target`, which keeps it
// loaded.
impl Platform for Java {
    fn wake(&self) {
        self.with(|env| unsafe { env.call_method_unchecked(&self.target, self.wake, VOID, &[]) }.map(drop));
    }
    fn request(&self, req: u32, op: u8, args: &[u8]) {
        self.with(|env| {
            let args = env.byte_array_from_slice(args)?;
            unsafe { env.call_method_unchecked(&self.target, self.request, VOID, &[JValue::Int(req as i32).as_jni(), JValue::Int(op as i32).as_jni(), JValue::Object(&args).as_jni()]) }.map(drop)
        });
    }
    fn intl(&self, op: u32, input: &str) -> String {
        self.with(|env| {
            let input = env.new_string(input)?;
            let out = unsafe { env.call_method_unchecked(&self.target, self.intl, ReturnType::Object, &[JValue::Int(op as i32).as_jni(), JValue::Object(&input).as_jni()]) }?.l()?;
            if out.is_null() {
                return Ok(String::new());
            }
            Ok(env.get_string(&JString::from(out))?.into())
        })
        .unwrap_or_default()
    }
    fn log(&self, level: u32, text: &str) {
        self.with(|env| {
            let text = env.new_string(text)?;
            unsafe { env.call_method_unchecked(&self.target, self.log, VOID, &[JValue::Int(level as i32).as_jni(), JValue::Object(&text).as_jni()]) }.map(drop)
        });
    }
}

fn text(env: &mut JNIEnv, s: &JString) -> String { env.get_string(s).map(Into::into).unwrap_or_default() }

/// Runs `call` with the engine; the default without one. Nothing unwinds into Java.
fn engine<T: Default>(core: jlong, call: impl FnOnce(&mut Engine) -> T) -> T {
    // Out of the map while it runs, so that a callback that calls back in finds nothing instead of a borrowed engine.
    let Ok(Some(mut e)) = ENGINES.try_with(|m| m.borrow_mut().remove(&core)) else { return T::default() };
    let result = catch_unwind(AssertUnwindSafe(|| call(&mut e)));
    ENGINES.with(|m| m.borrow_mut().insert(core, e));
    result.unwrap_or_default()
}

fn remote(core: jlong, call: impl FnOnce(&Remote)) {
    let remote = REMOTES.read().ok().and_then(|m| m.as_ref()?.get(&core).cloned());
    if let Some(r) = remote {
        let _ = catch_unwind(AssertUnwindSafe(|| call(&r)));
    }
}

macro_rules! export {
    ($(fn $name:ident($env:ident $(, $arg:ident: $ty:ty)*) $(-> $ret:ty)? $body:block)*) => {$(
        #[no_mangle]
        pub extern "system" fn $name<'l>(#[allow(unused_mut, unused_variables)] mut $env: JNIEnv<'l>, _: JObject<'l> $(, $arg: $ty)*) $(-> $ret)? $body
    )*};
}

/// Stores opened by `prepare` until their engine exists.
static PREPARED: std::sync::Mutex<Option<Arc<ihn_native::store::Shared>>> = std::sync::Mutex::new(None);

export! {
    fn Java_com_local_inhousenotes_core_NativeCore_prepare(env, files: JString<'l>, cache: JString<'l>) -> jstring {
        let (files, cache) = (text(&mut env, &files), text(&mut env, &cache));
        let result = catch_unwind(|| ihn_native::store::Shared::open(Path::new(&files), Path::new(&cache)));
        let error = match result {
            Ok(Ok(shared)) => {
                *PREPARED.lock().unwrap_or_else(|e| e.into_inner()) = Some(shared);
                return std::ptr::null_mut();
            }
            Ok(Err(e)) => e.1,
            Err(_) => "The store failed to open".into(),
        };
        env.new_string(error).map_or(std::ptr::null_mut(), |s| s.into_raw())
    }
    fn Java_com_local_inhousenotes_core_NativeCore_create(env, config: JByteArray<'l>, files: JString<'l>, cache: JString<'l>, platform: JObject<'l>) -> jlong {
        let java = match Java::new(&mut env, &platform) {
            Ok(j) => Arc::new(j),
            Err(_) => return 0,
        };
        let config = env.convert_byte_array(&config).unwrap_or_default();
        let (files, cache) = (text(&mut env, &files), text(&mut env, &cache));
        let result = catch_unwind(AssertUnwindSafe(|| {
            let options = Options::decode(&config).ok_or("The configuration is malformed")?;
            Engine::create(options, Path::new(&files), Path::new(&cache), java.clone())
        }))
        .unwrap_or_else(|_| Err("The engine failed to start".into()));
        drop(PREPARED.lock().unwrap_or_else(|e| e.into_inner()).take());
        match result {
            Ok(e) => {
                let id = NEXT.fetch_add(1, Ordering::Relaxed);
                if let Ok(mut m) = REMOTES.write() {
                    m.get_or_insert_default().insert(id, e.remote());
                }
                ENGINES.with(|m| m.borrow_mut().insert(id, e));
                // `wake` calls from before this line had no engine to pump.
                java.wake();
                id
            }
            Err(e) => {
                java.log(3, &format!("ihn: {e}"));
                0
            }
        }
    }
    fn Java_com_local_inhousenotes_core_NativeCore_destroy(env, core: jlong) {
        if let Ok(mut m) = REMOTES.write() {
            m.as_mut().and_then(|m| m.remove(&core));
        }
        let e = ENGINES.try_with(|m| m.borrow_mut().remove(&core)).ok().flatten();
        let _ = catch_unwind(AssertUnwindSafe(|| drop(e)));
    }
    fn Java_com_local_inhousenotes_core_NativeCore_frame(env, core: jlong, time: jdouble) -> jint { engine(core, |e| e.frame(time) as jint) }
    fn Java_com_local_inhousenotes_core_NativeCore_stream(env, core: jlong) -> jobject {
        let (at, len) = engine(core, |e| {
            let s = e.stream();
            (s.as_ptr() as usize, s.len())
        });
        if len == 0 {
            return std::ptr::null_mut();
        }
        // SAFETY: the engine keeps the bytes until the next `stream` or `destroy`; Kotlin reads them before.
        unsafe { env.new_direct_byte_buffer(at as *mut u8, len) }.map_or(std::ptr::null_mut(), |b| b.into_raw())
    }
    fn Java_com_local_inhousenotes_core_NativeCore_pointer(env, core: jlong, buf: JByteBuffer<'l>, len: jint) -> jint {
        let (Ok(at), Ok(size)) = (env.get_direct_buffer_address(&buf), env.get_direct_buffer_capacity(&buf)) else { return 0 };
        // SAFETY: a direct buffer of `size` bytes that Kotlin does not touch during the call. Copied: the app may run
        // code that asks Kotlin for something.
        let batch = unsafe { std::slice::from_raw_parts(at, size.min(len.max(0) as usize)) }.to_vec();
        engine(core, |e| e.pointer(&batch) as jint)
    }
    fn Java_com_local_inhousenotes_core_NativeCore_key(env, core: jlong, down: jboolean, key: JString<'l>, code: JString<'l>, meta: jint) -> jint {
        let (key, code) = (text(&mut env, &key), text(&mut env, &code));
        engine(core, |e| e.key(down != 0, &key, &code, meta as u32) as jint)
    }
    fn Java_com_local_inhousenotes_core_NativeCore_textEdit(env, core: jlong, key: jint, value: JString<'l>, start: jint, end: jint, action: jint) -> jint {
        let value = text(&mut env, &value);
        engine(core, |e| e.text_edit(key as u32, &value, start.max(0) as u32, end.max(0) as u32, action as u32) as jint)
    }
    fn Java_com_local_inhousenotes_core_NativeCore_wheel(env, core: jlong, x: jfloat, y: jfloat, dx: jfloat, dy: jfloat, meta: jint) -> jint {
        engine(core, |e| e.wheel(x, y, dx, dy, meta as u32) as jint)
    }
    fn Java_com_local_inhousenotes_core_NativeCore_lifecycle(env, core: jlong, code: jint, a: jdouble, b: jdouble, c: jdouble, s: JString<'l>) {
        let s = text(&mut env, &s);
        engine(core, |e| e.lifecycle(code as u8, a, b, c, &s))
    }
    fn Java_com_local_inhousenotes_core_NativeCore_viewport(env, core: jlong, w: jfloat, h: jfloat, dpr: jfloat, top: jfloat, right: jfloat, bottom: jfloat, left: jfloat) {
        engine(core, |e| e.viewport(Viewport { w, h, dpr, safe: [top, right, bottom, left] }))
    }
    fn Java_com_local_inhousenotes_core_NativeCore_media(env, core: jlong, dark: jboolean, still: jboolean, hover: jboolean, fine: jboolean) {
        engine(core, |e| e.media(media((dark != 0) as u8 | ((still != 0) as u8) << 1 | ((hover != 0) as u8) << 2 | ((fine != 0) as u8) << 3)))
    }
    fn Java_com_local_inhousenotes_core_NativeCore_complete(env, core: jlong, req: jint, status: jint, _obj: jint, data: jbyteArray) {
        // SAFETY: the parameter of this call; null becomes an empty array.
        let data = unsafe { JByteArray::from_raw(data) };
        let data = if data.is_null() { Vec::new() } else { env.convert_byte_array(&data).unwrap_or_default() };
        remote(core, |r| r.complete(req as u32, status, data));
    }
    fn Java_com_local_inhousenotes_core_NativeCore_message(env, core: jlong, chan: jint, data: JByteArray<'l>) {
        let data = env.convert_byte_array(&data).unwrap_or_default();
        remote(core, |r| r.message(chan as u8, data));
    }
    fn Java_com_local_inhousenotes_core_NativeCore_imageLoaded(env, core: jlong, image: jint, w: jint, h: jint) {
        remote(core, |r| r.image_loaded(image as u32, (w >= 0 && h >= 0).then_some((w as u32, h as u32))));
    }
    fn Java_com_local_inhousenotes_core_NativeCore_back(env, core: jlong) -> jboolean { engine(core, |e| e.back() as jboolean) }
    fn Java_com_local_inhousenotes_core_NativeCore_test(env, core: jlong, name: JString<'l>, args: JString<'l>) -> jstring {
        let (name, args) = (text(&mut env, &name), text(&mut env, &args));
        let out = engine(core, |e| e.test(&name, &args));
        env.new_string(out).map_or(std::ptr::null_mut(), |s| s.into_raw())
    }
}

