use objc2::{MainThreadMarker, sel};
use objc2_app_kit::NSApplication;

/// Send standalone Cmd+Q through the normal close request so a dirty project
/// still gets the Save/Discard/Cancel dialog. Never change a DAW's main menu.
pub fn route_quit_through_close() {
    let Some(main_thread) = MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(main_thread);
    let Some(application_menu) = app.mainMenu()
        .filter(|menu| menu.numberOfItems() > 0)
        .and_then(|menu| menu.itemAtIndex(0))
        .and_then(|item| item.submenu())
    else { return };
    for index in 0..application_menu.numberOfItems() {
        let Some(item) = application_menu.itemAtIndex(index) else { continue };
        if item.action() == Some(sel!(terminate:)) {
            // Winit installs Quit as a nil-target menu action. Cocoa resolves
            // performClose: through the key window's responder chain.
            unsafe { item.setAction(Some(sel!(performClose:))) };
            break;
        }
    }
}
