#import <UIKit/UIKit.h>

// Implemented by crates/ios_shell. winit calls UIApplicationMain from the
// Rust event loop, so the launcher only forwards the process entry point.
extern int rynthvx_ios_main(void);

int main(int argc, char **argv) {
    (void)argc;
    (void)argv;
    @autoreleasepool {
        return rynthvx_ios_main();
    }
}
