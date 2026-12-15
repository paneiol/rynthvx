#![cfg(target_os = "ios")]

/// Entry point called by the tiny Objective-C launcher in `ios/RynthVX/main.m`.
/// winit owns `UIApplicationMain`; this function must run on the main thread.
#[unsafe(no_mangle)]
pub extern "C" fn rynthvx_ios_main() -> i32 {
    match rynthvx::app_entry::run() {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("RynthVX iOS app failed: {error}");
            1
        }
    }
}
