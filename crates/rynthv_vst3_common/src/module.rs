use std::{path::PathBuf, sync::Once};

pub fn initialize() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        if let Some(module) = pin_module()
            && let Some(contents) = module.parent().and_then(|dir| dir.parent())
        {
            rynthvx::plugin::set_resource_directory(contents.join("Resources"));
        }
    });
}

#[cfg(windows)]
fn pin_module() -> Option<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows::Win32::{Foundation::HMODULE, System::LibraryLoader::GetModuleFileNameW};
    crate::view::pin_dll_for_worker_pools();
    let handle = HMODULE(crate::view::current_module_hinstance() as _);
    if handle.0.is_null() {
        return None;
    }
    let mut path = vec![0u16; 32768];
    let len = unsafe { GetModuleFileNameW(Some(handle), &mut path) } as usize;
    (len > 0 && len < path.len()).then(|| OsString::from_wide(&path[..len]).into())
}

#[cfg(unix)]
fn pin_module() -> Option<PathBuf> {
    use std::{
        ffi::{CStr, OsStr},
        os::unix::ffi::OsStrExt,
    };
    let mut info = std::mem::MaybeUninit::<libc::Dl_info>::uninit();
    // dladdr resolves this module even when the host loads several VST3s.
    unsafe {
        if libc::dladdr(pin_module as *const () as _, info.as_mut_ptr()) == 0 {
            return None;
        }
        let filename = info.assume_init().dli_fname;
        if filename.is_null() {
            return None;
        }
        let path = PathBuf::from(OsStr::from_bytes(CStr::from_ptr(filename).to_bytes()));
        // Keep the code mapped for worker threads after the host drops its reference.
        libc::dlopen(filename, libc::RTLD_LAZY | libc::RTLD_NOLOAD);
        Some(path)
    }
}
