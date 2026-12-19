//! Only the platform crate crosses the C ABI. No borrowed pointer is retained.
//! Calls must originate on the platform UI thread. Callbacks only enqueue owned data.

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
pub use abi::{call, listen, window_owner};

/// Portable test environments cannot invoke native actions.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn call(_input: &str) -> Result<String, &'static str> {
    Err("平台不支持")
}
