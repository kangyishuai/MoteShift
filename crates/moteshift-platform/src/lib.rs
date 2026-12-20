//! Only the platform crate crosses the C ABI. No borrowed pointer is retained.
//! UI operations originate on the UI thread. Callbacks enqueue owned data.
//! The child-pipe reader is a separate worker-only API.
mod pipe;
pub use pipe::read_pipe;

#[cfg(any(target_os = "macos", target_os = "windows"))]
mod abi {
    use std::sync::OnceLock;
    static OWNER: OnceLock<std::thread::ThreadId> = OnceLock::new();
    static CALLBACK: OnceLock<Box<dyn Fn(String) + Send + Sync>> = OnceLock::new();
    unsafe extern "C" {
        fn ms_window_owner() -> i32;
        fn ms_dispatch(
            request: *const u8,
            len: usize,
            reply: *mut u8,
            capacity: usize,
            emit: extern "C" fn(*const u8, usize),
            check: extern "C" fn() -> i32,
        ) -> usize;
    }

    extern "C" fn receive(data: *const u8, len: usize) {
        if data.is_null() || len == 0 || len > 4 * 1024 * 1024 {
            return;
        }
        // SAFETY: the native callback holds a valid immutable byte span until it returns.
        let slice = unsafe { std::slice::from_raw_parts(data, len) };
        if let Ok(event) = std::str::from_utf8(slice)
            && let Some(emit) = CALLBACK.get()
        {
            let _ =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| emit(event.to_owned())));
        }
    }

    /// Accept a window worker only on inherited channels from the same image.
    /// No identifiers or process paths leave the native implementation.
    pub fn window_owner() -> bool {
        // SAFETY: ms_window_owner has no arguments and returns a scalar. It
        // inspects only the caller and its launch channel. It retains nothing.
        unsafe { ms_window_owner() == 1 }
    }

    /// Install the process's bounded event forwarder once, before opening a device.
    pub fn listen(f: impl Fn(String) + Send + Sync + 'static) -> bool {
        OWNER.set(std::thread::current().id()).is_ok() && CALLBACK.set(Box::new(f)).is_ok()
    }

    /// Send an owned, UTF-8 JSON request. The host selects the operation, never a web page.
    pub fn call(input: &str) -> Result<String, &'static str> {
        dispatch(input, deny)
    }

    type Decision = Box<dyn FnOnce() -> bool>;
    thread_local! {static CHECK:std::cell::RefCell<Option<Decision>>=const{std::cell::RefCell::new(None)};}
    struct Clear;
    impl Drop for Clear {
        fn drop(&mut self) {
            CHECK.with_borrow_mut(|slot| *slot = None);
        }
    }

    extern "C" fn deny() -> i32 {
        0
    }
    extern "C" fn decide() -> i32 {
        std::panic::catch_unwind(|| {
            CHECK
                .with_borrow_mut(Option::take)
                .map_or(0, |check| i32::from(check()))
        })
        .unwrap_or(0)
    }

    /// A one-shot, UI-thread-only check just before the native operation.
    /// No context pointers cross the ABI. Reentry and late callbacks fail closed.
    pub fn guarded(
        input: &str,
        live: impl FnOnce() -> bool + 'static,
    ) -> Result<String, &'static str> {
        if CHECK.with_borrow(Option::is_some) {
            return Err("前一次操作尚未完成");
        }
        CHECK.with_borrow_mut(|slot| *slot = Some(Box::new(live)));
        let _clear = Clear;
        dispatch(input, decide)
    }
    fn dispatch(input: &str, check: extern "C" fn() -> i32) -> Result<String, &'static str> {
        if OWNER.get() != Some(&std::thread::current().id()) || CALLBACK.get().is_none() {
            return Err("系统操作只能在已注册的主线程调用");
        }
        if input.len() > 4 * 1024 * 1024 {
            return Err("请求过大");
        }
        let mut output = vec![0u8; 512 * 1024];
        // SAFETY: ms_dispatch is linked from this crate's matching platform source,
        // reads exactly len bytes and bounds its copy by capacity. Neither span escapes.
        let n = unsafe {
            ms_dispatch(
                input.as_ptr(),
                input.len(),
                output.as_mut_ptr(),
                output.len(),
                receive,
                check,
            )
        };
        if n == 0 || n > output.len() {
            return Err("本机操作没有返回完整结果");
        }
        output.truncate(n);
        String::from_utf8(output).map_err(|_| "系统响应编码错误")
    }
}
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub use abi::{call, guarded, listen, window_owner};

/// Portable test environments cannot invoke native actions.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn call(_input: &str) -> Result<String, &'static str> {
    Err("平台不支持")
}
