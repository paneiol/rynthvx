// Shared Objective-C helpers for the native iOS bridges.
// Not part of the Rust FFI surface.

#import <UIKit/UIKit.h>

void RynthvxDialogLog(NSString *format, ...) NS_FORMAT_FUNCTION(1, 2);
char *RynthvxCopyUTF8(NSString *string);

// The winit window is preferred because LiveContainer can expose additional
// key windows/scenes to the guest process. Must be called on the main thread.
UIWindow *RynthvxAppWindow(void);

void rynthvx_ios_free_string(char *string);
