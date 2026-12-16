#![allow(non_snake_case)]
#![allow(clippy::missing_safety_doc)]

mod ara_doc;
mod ara_model;
mod component;
mod controller;
mod factory;
mod ids;

use factory::RynthAraFactory;
use std::ffi::c_void;
use vst3::{ComWrapper, Steinberg::IPluginFactory};

#[unsafe(no_mangle)]
pub unsafe extern "system" fn InitDll() -> bool {
    true
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn ExitDll() -> bool {
    true
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn GetPluginFactory() -> *mut c_void {
    ComWrapper::new(RynthAraFactory::new())
        .to_com_ptr::<IPluginFactory>()
        .map_or(std::ptr::null_mut(), |p| p.into_raw().cast())
}

#[cfg(unix)]
#[cfg_attr(target_os = "linux", unsafe(export_name = "ModuleEntry"))]
#[cfg_attr(target_os = "macos", unsafe(export_name = "bundleEntry"))]
pub extern "C" fn module_entry(_: *mut c_void) -> bool {
    true
}

#[cfg(unix)]
#[cfg_attr(target_os = "linux", unsafe(export_name = "ModuleExit"))]
#[cfg_attr(target_os = "macos", unsafe(export_name = "bundleExit"))]
pub extern "C" fn module_exit() -> bool {
    true
}
