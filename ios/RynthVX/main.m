#import <AVFoundation/AVFoundation.h>
#import <UIKit/UIKit.h>

// Implemented by crates/ios_shell. winit calls UIApplicationMain from the
// Rust event loop, so the launcher only forwards the process entry point.
extern int rynthvx_ios_main(void);
extern void rynthvx_ios_menu_boot(void);
extern void rynthvx_ios_pencil_boot(void);
extern void rynthvx_ios_input_boot(void);

// RynthVX is a synthesizer, so configure the shared audio session for
// playback before cpal/CoreMIDI initialize:
//  - AVAudioSessionCategoryPlayback keeps output audible with the ring/silent
//    switch and allows it to continue when the app is backgrounded
//    (UIBackgroundModes: audio in Info.plist).
//  - cpal's iOS backend reads the session's sample rate and channel counts
//    when it enumerates the default device, so the session has to be active
//    first; requesting 48 kHz matches the engine's native render rate.
//  - cpal observes interruption and route-change notifications itself and
//    re-activates the session after an interruption ends.
static void rynthvx_configure_audio_session(void) {
    NSError *error = nil;
    AVAudioSession *session = [AVAudioSession sharedInstance];
    if (![session setCategory:AVAudioSessionCategoryPlayback error:&error]) {
        NSLog(@"[rynthvx-ios] AVAudioSession setCategory failed: %@", error);
    }
    error = nil;
    if (![session setPreferredSampleRate:48000.0 error:&error]) {
        NSLog(@"[rynthvx-ios] AVAudioSession setPreferredSampleRate failed: %@", error);
    }
    error = nil;
    if (![session setActive:YES error:&error]) {
        NSLog(@"[rynthvx-ios] AVAudioSession setActive failed: %@", error);
    }
}

int main(int argc, char **argv) {
    (void)argc;
    (void)argv;
    @autoreleasepool {
        rynthvx_configure_audio_session();
        rynthvx_ios_menu_boot();
        rynthvx_ios_pencil_boot();
        rynthvx_ios_input_boot();
        return rynthvx_ios_main();
    }
}
