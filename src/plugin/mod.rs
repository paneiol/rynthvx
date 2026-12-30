pub mod audio;
pub mod midi;
pub mod state;
pub mod transport;

pub use audio::{PluginAudioEngine, PluginMixSnapshot};
pub use midi::{VIRTUAL_MIDI_PORT, VirtualMidiEvent, VirtualMidiQueue};
pub use state::{
    AraBridgeUiStatus, AraRegionInfo, AraTrackBinding, AraUiState, DEFAULT_PLUGIN_WINDOW_HEIGHT,
    DEFAULT_PLUGIN_WINDOW_WIDTH, HostCapabilities, HostCommand, HostMode,
    MAX_PLUGIN_STEREO_BUSES, MIN_PLUGIN_WINDOW_HEIGHT, MIN_PLUGIN_WINDOW_HEIGHT_CONDENSED,
    MIN_PLUGIN_WINDOW_WIDTH, PluginChannelLayout, PluginHostBridge, PluginSavedState,
    SessionConfiguration, UiBridgeEvent,
};
pub use transport::{HostMeterPoint, HostTempoPoint, HostTransportSnapshot, sync_time_axis_from_host};

pub const RESIZE_GRIP_SIZE: f32 = 18.0;

// Each VST3 module has its own copy of the engine. The process executable is the DAW.
static RESOURCES: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

pub fn set_resource_directory(path: std::path::PathBuf) {
    let _ = RESOURCES.set(path);
}

pub(crate) fn resource_directory() -> Option<&'static std::path::Path> {
    RESOURCES.get().map(|p| p.as_path())
}
