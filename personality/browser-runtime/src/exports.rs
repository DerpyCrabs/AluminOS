/// Instantiate once, in a dedicated parent module; exports the owned queue ABI.
#[macro_export]
macro_rules! export_browser_runtime {
    ($slot:ident, $backend:ty, $capacity:expr, $fatal:path) => {
        pub static $slot: $crate::Activation<$backend, $capacity> = $crate::Activation::new($fatal);
        #[unsafe(no_mangle)]
        pub extern "C" fn aluminos_browser_v1_assert_owner_thread() {
            $slot.get().assert_owner_thread();
        }
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn aluminos_browser_v1_enqueue(task: $crate::BrowserTask) {
            unsafe {
                $slot.get().enqueue(task);
            }
        }
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn aluminos_browser_v1_enqueue_after(
            ms: u64,
            task: $crate::BrowserTask,
        ) -> u64 {
            unsafe { $slot.get().enqueue_after(ms, task) }
        }
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn aluminos_browser_v1_enqueue_after_ns(
            ns: u64,
            task: $crate::BrowserTask,
        ) -> u64 {
            unsafe { $slot.get().enqueue_after_ns(ns, task) }
        }
        #[unsafe(no_mangle)]
        pub extern "C" fn aluminos_browser_v1_cancel_task(token: u64) {
            $slot.get().cancel_task(token);
        }
        #[unsafe(no_mangle)]
        pub extern "C" fn aluminos_browser_v1_dispatch_one() {
            $slot.get().dispatch_one();
        }
        #[unsafe(no_mangle)]
        pub extern "C" fn aluminos_browser_v1_dispatch_ready() {
            $slot.get().dispatch_ready();
        }
        #[unsafe(no_mangle)]
        pub extern "C" fn aluminos_browser_v1_quit_requested() -> u32 {
            u32::from($slot.get().quit_requested())
        }
        #[unsafe(no_mangle)]
        pub extern "C" fn aluminos_browser_v1_request_quit() {
            $slot.get().request_quit();
        }
    };
}
