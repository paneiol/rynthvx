// Apple Pencil double-tap and squeeze bridge.
//
// A single UIPencilInteraction is attached to winit's root view once its
// window exists. The delegate forwards gestures to Rust
// (rynthvx_ios_pencil_event) with 0 = double-tap and 1 = squeeze; Rust maps
// them to the action chosen in Settings > Shortcuts > Apple Pencil and applies
// it on the next egui frame with the same modal guard as native menu commands.

#import "BridgeInternal.h"
#import <UIKit/UIKit.h>
#import <dispatch/dispatch.h>

// Exported by src/ui/pencil.rs. Safe before egui registers its Context: the
// event stays queued until the next frame.
extern void rynthvx_ios_pencil_event(int kind);

static const int RynthvxPencilKindDoubleTap = 0;
static const int RynthvxPencilKindSqueeze = 1;

static void RynthvxPencilForward(int kind) {
    RynthvxDialogLog(@"pencil: %@", kind == RynthvxPencilKindDoubleTap ? @"double-tap" : @"squeeze");
    rynthvx_ios_pencil_event(kind);
}

@interface RynthvxPencilDelegate : NSObject <UIPencilInteractionDelegate>
@end

@implementation RynthvxPencilDelegate

#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-implementations"
// iOS 15 - 17.4 callback. On iOS 17.5 and later UIKit calls
// pencilInteraction:didReceiveTap: below; ignoring the legacy callback there
// guarantees one physical double-tap never enqueues two commands.
- (void)pencilInteractionDidTap:(UIPencilInteraction *)interaction {
    (void)interaction;
    if (@available(iOS 17.5, *)) {
        return;
    }
    RynthvxPencilForward(RynthvxPencilKindDoubleTap);
}
#pragma clang diagnostic pop

- (void)pencilInteraction:(UIPencilInteraction *)interaction
             didReceiveTap:(UIPencilInteractionTap *)tap API_AVAILABLE(ios(17.5)) {
    (void)interaction;
    (void)tap;
    RynthvxPencilForward(RynthvxPencilKindDoubleTap);
}

- (void)pencilInteraction:(UIPencilInteraction *)interaction
         didReceiveSqueeze:(UIPencilInteractionSqueeze *)squeeze API_AVAILABLE(ios(17.5)) {
    (void)interaction;
    // Squeeze reports began/changed/ended/cancelled; act once on release.
    if (squeeze.phase != UIPencilInteractionPhaseEnded) {
        return;
    }
    RynthvxPencilForward(RynthvxPencilKindSqueeze);
}

@end

static RynthvxPencilDelegate *RynthvxPencilDelegateInstance;
static UIPencilInteraction *RynthvxPencilInteraction;
static __weak UIView *RynthvxPencilView;
static id RynthvxPencilKeyObserver;
static id RynthvxPencilVisibleObserver;
static id RynthvxPencilActiveObserver;

static void RynthvxPencilAttach(void) {
    if (![NSThread isMainThread]) {
        dispatch_async(dispatch_get_main_queue(), ^{
            RynthvxPencilAttach();
        });
        return;
    }
    // Only attach to winit's own window. LiveContainer can expose host windows
    // alongside the guest scene, and RynthvxAppWindow() falls back to a key
    // window when no WinitUIWindow exists yet.
    UIWindow *window = RynthvxAppWindow();
    if (!window) {
        return;
    }
    Class winitWindowClass = NSClassFromString(@"WinitUIWindow");
    if (winitWindowClass && ![window isKindOfClass:winitWindowClass]) {
        return;
    }
    // WinitViewController installs winit's WinitUIView as its view; fall back
    // to the window itself if the root view is not available.
    UIView *view = window.rootViewController.view ?: window;
    if (RynthvxPencilInteraction && RynthvxPencilView == view) {
        return;
    }
    if (!RynthvxPencilDelegateInstance) {
        RynthvxPencilDelegateInstance = [[RynthvxPencilDelegate alloc] init];
    }
    if (RynthvxPencilInteraction && RynthvxPencilView) {
        [RynthvxPencilView removeInteraction:RynthvxPencilInteraction];
    }
    // init(delegate:) needs iOS 17.5; init + the delegate property work on 12.1+.
    UIPencilInteraction *interaction = [[UIPencilInteraction alloc] init];
    interaction.delegate = RynthvxPencilDelegateInstance;
    [view addInteraction:interaction];
    RynthvxPencilInteraction = interaction;
    RynthvxPencilView = view;
    RynthvxDialogLog(@"pencil: interaction attached to %@", NSStringFromClass(view.class));
}

// Called from main.m before winit enters UIApplicationMain. Winit creates its
// window later from the Rust event loop, so we attach when that window becomes
// visible/key (and retry when the app becomes active).
void rynthvx_ios_pencil_boot(void) {
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        NSNotificationCenter *center = [NSNotificationCenter defaultCenter];
        NSOperationQueue *queue = [NSOperationQueue mainQueue];
        RynthvxPencilKeyObserver = [center addObserverForName:UIWindowDidBecomeKeyNotification
                                                       object:nil
                                                        queue:queue
                                                   usingBlock:^(NSNotification *notification) {
            (void)notification;
            RynthvxPencilAttach();
        }];
        RynthvxPencilVisibleObserver = [center addObserverForName:UIWindowDidBecomeVisibleNotification
                                                           object:nil
                                                            queue:queue
                                                       usingBlock:^(NSNotification *notification) {
            (void)notification;
            RynthvxPencilAttach();
        }];
        RynthvxPencilActiveObserver = [center addObserverForName:UIApplicationDidBecomeActiveNotification
                                                          object:nil
                                                           queue:queue
                                                      usingBlock:^(NSNotification *notification) {
            (void)notification;
            RynthvxPencilAttach();
        }];
        RynthvxPencilAttach();
    });
}
