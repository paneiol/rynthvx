// iPadOS mouse, trackpad, and hardware keyboard bridge.
//
// Vendored winit 0.30.13 on iOS only delivers UITouch (primary pointer) and
// UIKeyInput (insertText:/deleteBackward). This shim attaches three
// non-interfering gesture recognizers to WinitUIView and forwards hardware
// UIPress events (via USB HID usage codes) to src/ui/ios_input.rs:
//   - UIHoverGestureRecognizer -> rynthvx_ios_pointer_hover
//   - UIPanGestureRecognizer (scroll-wheel/trackpad only) -> rynthvx_ios_pointer_scroll
//   - UILongPressGestureRecognizer (secondary button, 0s) -> rynthvx_ios_pointer_secondary
//   - UIPinchGestureRecognizer (trackpad / touch) -> rynthvx_ios_pointer_zoom
//   - pressesBegan/Ended/Cancelled on WinitUIView -> rynthvx_ios_key_event

#import "BridgeInternal.h"
#import <UIKit/UIKit.h>
#import <dispatch/dispatch.h>
#import <objc/runtime.h>

extern void rynthvx_ios_pointer_hover(float x, float y, uint32_t modifiers);
extern void rynthvx_ios_pointer_scroll(float dx, float dy, uint32_t modifiers);
extern void rynthvx_ios_pointer_secondary(float x, float y, int pressed, uint32_t modifiers);
extern void rynthvx_ios_pointer_zoom(float delta, uint32_t modifiers);
extern void rynthvx_ios_key_event(int hid_usage, int pressed, int repeat, uint32_t modifiers);
extern void rynthvx_ios_set_modifiers(uint32_t modifiers);

static const uint32_t RynthvxModShift = 1u << 0;
static const uint32_t RynthvxModCtrl = 1u << 1;
static const uint32_t RynthvxModAlt = 1u << 2;
static const uint32_t RynthvxModCommand = 1u << 3;

static uint32_t RynthvxEncodeModifiers(UIKeyModifierFlags flags) {
    uint32_t bits = 0;
    if (flags & UIKeyModifierShift) {
        bits |= RynthvxModShift;
    }
    if (flags & UIKeyModifierControl) {
        bits |= RynthvxModCtrl;
    }
    if (flags & UIKeyModifierAlternate) {
        bits |= RynthvxModAlt;
    }
    if (flags & UIKeyModifierCommand) {
        bits |= RynthvxModCommand;
    }
    return bits;
}

static uint32_t RynthvxLastModifiers = 0;

static void RynthvxForwardPresses(NSSet<UIPress *> *presses, BOOL pressed) {
    for (UIPress *press in presses) {
        UIKey *key = press.key;
        if (!key) {
            continue;
        }
        uint32_t mods = RynthvxEncodeModifiers(key.modifierFlags);
        RynthvxLastModifiers = mods;
        rynthvx_ios_key_event((int)key.keyCode, pressed ? 1 : 0, 0, mods);
    }
}

typedef void (*RynthvxPressesIMP)(id, SEL, NSSet<UIPress *> *, UIPressesEvent *);
static RynthvxPressesIMP RynthvxOrigPressesBegan;
static RynthvxPressesIMP RynthvxOrigPressesEnded;
static RynthvxPressesIMP RynthvxOrigPressesCancelled;

static void RynthvxPressesBegan(id self, SEL _cmd, NSSet<UIPress *> *presses, UIPressesEvent *event) {
    RynthvxForwardPresses(presses, YES);
    if (RynthvxOrigPressesBegan) {
        RynthvxOrigPressesBegan(self, _cmd, presses, event);
    }
}

static void RynthvxPressesEnded(id self, SEL _cmd, NSSet<UIPress *> *presses, UIPressesEvent *event) {
    RynthvxForwardPresses(presses, NO);
    if (RynthvxOrigPressesEnded) {
        RynthvxOrigPressesEnded(self, _cmd, presses, event);
    }
}

static void RynthvxPressesCancelled(id self, SEL _cmd, NSSet<UIPress *> *presses, UIPressesEvent *event) {
    RynthvxForwardPresses(presses, NO);
    if (RynthvxOrigPressesCancelled) {
        RynthvxOrigPressesCancelled(self, _cmd, presses, event);
    }
}

static void RynthvxInstallPressHook(Class cls, SEL selector, IMP newImp, RynthvxPressesIMP *origOut) {
    Method existing = class_getInstanceMethod(cls, selector);
    if (!existing) {
        class_addMethod(cls, selector, newImp, "v@:@@");
        return;
    }
    if (class_addMethod(cls, selector, newImp, method_getTypeEncoding(existing))) {
        *origOut = (RynthvxPressesIMP)method_getImplementation(existing);
    } else {
        *origOut = (RynthvxPressesIMP)method_setImplementation(existing, newImp);
    }
}

static void RynthvxInstallKeyHooksIfNeeded(Class viewClass) {
    static BOOL installed = NO;
    if (installed || !viewClass) {
        return;
    }
    Class winitViewClass = NSClassFromString(@"WinitUIView");
    if (winitViewClass && ![viewClass isSubclassOfClass:winitViewClass]) {
        return;
    }
    installed = YES;
    RynthvxInstallPressHook(viewClass, @selector(pressesBegan:withEvent:),
                            (IMP)RynthvxPressesBegan, &RynthvxOrigPressesBegan);
    RynthvxInstallPressHook(viewClass, @selector(pressesEnded:withEvent:),
                            (IMP)RynthvxPressesEnded, &RynthvxOrigPressesEnded);
    RynthvxInstallPressHook(viewClass, @selector(pressesCancelled:withEvent:),
                            (IMP)RynthvxPressesCancelled, &RynthvxOrigPressesCancelled);
    RynthvxDialogLog(@"input: installed UIPress hooks on %@", NSStringFromClass(viewClass));
}

@interface RynthvxInputHandler : NSObject <UIGestureRecognizerDelegate>
@end

static RynthvxInputHandler *RynthvxInputHandlerInstance;
static __weak UIView *RynthvxInputView;
static UIHoverGestureRecognizer *RynthvxHoverRecognizer;
static UIPanGestureRecognizer *RynthvxScrollRecognizer;
static UILongPressGestureRecognizer *RynthvxSecondaryRecognizer;
static UIPinchGestureRecognizer *RynthvxPinchRecognizer;
static id RynthvxInputKeyObserver;
static id RynthvxInputVisibleObserver;
static id RynthvxInputActiveObserver;

@implementation RynthvxInputHandler

// UIGestureRecognizer has no "required button" property (buttonMask reports
// the last event only), so filter events in the delegate instead. Only the
// secondary-click long press checks the button mask; hover and scroll pass
// everything through.
- (BOOL)gestureRecognizer:(UIGestureRecognizer *)gestureRecognizer
       shouldReceiveEvent:(UIEvent *)event {
    if (gestureRecognizer == RynthvxSecondaryRecognizer) {
        if (gestureRecognizer.state != UIGestureRecognizerStatePossible) {
            return YES;
        }
        return (event.buttonMask & UIEventButtonMaskSecondary) != 0;
    }
    return YES;
}

- (BOOL)gestureRecognizerShouldBegin:(UIGestureRecognizer *)gestureRecognizer {
    if (gestureRecognizer == RynthvxSecondaryRecognizer) {
        return (gestureRecognizer.buttonMask & UIEventButtonMaskSecondary) != 0;
    }
    return YES;
}

- (BOOL)gestureRecognizer:(UIGestureRecognizer *)gestureRecognizer
    shouldRecognizeSimultaneouslyWithGestureRecognizer:(UIGestureRecognizer *)other {
    (void)gestureRecognizer;
    (void)other;
    return YES;
}

- (void)handleHover:(UIHoverGestureRecognizer *)recognizer {
    UIView *view = recognizer.view;
    if (!view) {
        return;
    }
    if (recognizer.state == UIGestureRecognizerStateBegan ||
        recognizer.state == UIGestureRecognizerStateChanged) {
        CGPoint p = [recognizer locationInView:view];
        uint32_t mods = RynthvxEncodeModifiers(recognizer.modifierFlags);
        RynthvxLastModifiers = mods;
        rynthvx_ios_pointer_hover((float)p.x, (float)p.y, mods);
    }
}

- (void)handleScroll:(UIPanGestureRecognizer *)recognizer {
    UIView *view = recognizer.view;
    if (!view) {
        return;
    }
    if (recognizer.state == UIGestureRecognizerStateBegan ||
        recognizer.state == UIGestureRecognizerStateChanged) {
        CGPoint delta = [recognizer translationInView:view];
        [recognizer setTranslation:CGPointZero inView:view];
        if (delta.x != 0.0 || delta.y != 0.0) {
            uint32_t mods = RynthvxEncodeModifiers(recognizer.modifierFlags);
            RynthvxLastModifiers = mods;
            rynthvx_ios_pointer_scroll((float)delta.x, (float)delta.y, mods);
        }
    }
}

- (void)handlePinch:(UIPinchGestureRecognizer *)recognizer {
    if (!recognizer.view) {
        return;
    }
    if (recognizer.state == UIGestureRecognizerStateBegan ||
        recognizer.state == UIGestureRecognizerStateChanged) {
        // scale is cumulative since the gesture began; send the per-step
        // factor and reset so egui receives incremental zoom events.
        CGFloat scale = recognizer.scale;
        recognizer.scale = 1.0;
        if (scale > 0.0 && scale != 1.0) {
            uint32_t mods = RynthvxEncodeModifiers(recognizer.modifierFlags);
            RynthvxLastModifiers = mods;
            rynthvx_ios_pointer_zoom((float)scale, mods);
        }
    }
}

- (void)handleSecondary:(UILongPressGestureRecognizer *)recognizer {
    UIView *view = recognizer.view;
    if (!view) {
        return;
    }
    CGPoint p = [recognizer locationInView:view];
    uint32_t mods = RynthvxEncodeModifiers(recognizer.modifierFlags);
    RynthvxLastModifiers = mods;
    if (recognizer.state == UIGestureRecognizerStateBegan) {
        rynthvx_ios_pointer_secondary((float)p.x, (float)p.y, 1, mods);
    } else if (recognizer.state == UIGestureRecognizerStateEnded ||
               recognizer.state == UIGestureRecognizerStateCancelled ||
               recognizer.state == UIGestureRecognizerStateFailed) {
        rynthvx_ios_pointer_secondary((float)p.x, (float)p.y, 0, mods);
    }
}

@end

static void RynthvxInputAttach(void) {
    if (![NSThread isMainThread]) {
        dispatch_async(dispatch_get_main_queue(), ^{
            RynthvxInputAttach();
        });
        return;
    }
    UIWindow *window = RynthvxAppWindow();
    if (!window) {
        return;
    }
    Class winitWindowClass = NSClassFromString(@"WinitUIWindow");
    if (winitWindowClass && ![window isKindOfClass:winitWindowClass]) {
        return;
    }
    UIView *view = window.rootViewController.view ?: window;
    if (RynthvxInputView == view && RynthvxHoverRecognizer) {
        return;
    }
    if (!RynthvxInputHandlerInstance) {
        RynthvxInputHandlerInstance = [[RynthvxInputHandler alloc] init];
    }
    if (RynthvxInputView) {
        if (RynthvxHoverRecognizer) [RynthvxInputView removeGestureRecognizer:RynthvxHoverRecognizer];
        if (RynthvxScrollRecognizer) [RynthvxInputView removeGestureRecognizer:RynthvxScrollRecognizer];
        if (RynthvxSecondaryRecognizer) [RynthvxInputView removeGestureRecognizer:RynthvxSecondaryRecognizer];
        if (RynthvxPinchRecognizer) [RynthvxInputView removeGestureRecognizer:RynthvxPinchRecognizer];
    }

    UIHoverGestureRecognizer *hover =
        [[UIHoverGestureRecognizer alloc] initWithTarget:RynthvxInputHandlerInstance
                                                  action:@selector(handleHover:)];
    hover.delegate = RynthvxInputHandlerInstance;
    [view addGestureRecognizer:hover];
    RynthvxHoverRecognizer = hover;

    UIPanGestureRecognizer *scroll =
        [[UIPanGestureRecognizer alloc] initWithTarget:RynthvxInputHandlerInstance
                                                action:@selector(handleScroll:)];
    scroll.allowedScrollTypesMask = UIScrollTypeMaskAll;
    scroll.allowedTouchTypes = @[];
    scroll.maximumNumberOfTouches = 0;
    scroll.cancelsTouchesInView = NO;
    scroll.delaysTouchesBegan = NO;
    scroll.delegate = RynthvxInputHandlerInstance;
    [view addGestureRecognizer:scroll];
    RynthvxScrollRecognizer = scroll;

    UILongPressGestureRecognizer *secondary =
        [[UILongPressGestureRecognizer alloc] initWithTarget:RynthvxInputHandlerInstance
                                                      action:@selector(handleSecondary:)];
    secondary.allowedTouchTypes = @[@(UITouchTypeIndirectPointer)];
    secondary.numberOfTouchesRequired = 1;
    secondary.minimumPressDuration = 0.0;
    secondary.allowableMovement = CGFLOAT_MAX;
    secondary.cancelsTouchesInView = NO;
    secondary.delaysTouchesBegan = NO;
    secondary.delegate = RynthvxInputHandlerInstance;
    [view addGestureRecognizer:secondary];
    RynthvxSecondaryRecognizer = secondary;

    // Pinch (trackpad and touch screen). Raw zoom events take priority over
    // egui's multi-touch fallback in timeline.rs, so a touch pinch is never
    // applied twice.
    UIPinchGestureRecognizer *pinch =
        [[UIPinchGestureRecognizer alloc] initWithTarget:RynthvxInputHandlerInstance
                                                  action:@selector(handlePinch:)];
    pinch.cancelsTouchesInView = NO;
    pinch.delaysTouchesBegan = NO;
    pinch.delegate = RynthvxInputHandlerInstance;
    [view addGestureRecognizer:pinch];
    RynthvxPinchRecognizer = pinch;

    RynthvxInputView = view;
    RynthvxInstallKeyHooksIfNeeded(view.class);
    RynthvxDialogLog(@"input: pointer recognizers attached to %@", NSStringFromClass(view.class));
}

void rynthvx_ios_input_boot(void) {
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        NSNotificationCenter *center = [NSNotificationCenter defaultCenter];
        NSOperationQueue *queue = [NSOperationQueue mainQueue];
        RynthvxInputKeyObserver = [center addObserverForName:UIWindowDidBecomeKeyNotification
                                                      object:nil
                                                       queue:queue
                                                  usingBlock:^(NSNotification *notification) {
            (void)notification;
            RynthvxInputAttach();
        }];
        RynthvxInputVisibleObserver = [center addObserverForName:UIWindowDidBecomeVisibleNotification
                                                          object:nil
                                                           queue:queue
                                                      usingBlock:^(NSNotification *notification) {
            (void)notification;
            RynthvxInputAttach();
        }];
        RynthvxInputActiveObserver = [center addObserverForName:UIApplicationDidBecomeActiveNotification
                                                         object:nil
                                                          queue:queue
                                                     usingBlock:^(NSNotification *notification) {
            (void)notification;
            RynthvxInputAttach();
        }];
        RynthvxInputAttach();
    });
}
