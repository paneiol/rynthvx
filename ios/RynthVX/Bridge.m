// Native iOS bridge for dialogs and the clipboard.
//
// The Rust app (src/dialogs.rs, src/os_clipboard.rs) calls these C functions
// on the main thread, or from a worker thread for the asynchronous Open
// dialog. rfd has no iOS backend and arboard has no iOS backend, so the
// desktop equivalents are replaced with UIKit presentations on the main
// thread:
//
//   - pick_file / pick_files / pick_folder: UIDocumentPickerViewController,
//     presented over the winit root view controller. The selected items are
//     imported into Documents/Imports/<uuid>/ so the returned paths stay
//     valid after the system's temporary copy is cleaned up (items that are
//     already inside the app's Documents folder are returned as-is).
//   - save_file: a UIAlertController asking for a file name; the file is
//     saved to Documents/Exports/ (or the dialog's start directory when it
//     is itself inside Documents), which is visible in the Files app.
//   - MessageDialog: UIAlertController with the requested buttons.
//   - Clipboard: UIPasteboard.
//
// The rfd-style API is synchronous, so each presentation spins the main run
// loop until its completion handler fires. winit's iOS backend queues events
// that arrive while the app is inside a user callback, so pumping the run
// loop here does not re-enter the egui frame that opened the dialog. Calls
// from a worker thread are forwarded synchronously to the main queue, where
// the main run loop services them.

#import <UIKit/UIKit.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#import <CoreFoundation/CoreFoundation.h>
#import <dispatch/dispatch.h>
#import <stdarg.h>
#import <stdbool.h>
#import <stdlib.h>
#import <string.h>

// Implemented by the vendored winit iOS backend (app_state.rs). While this
// bridge pumps a nested run loop for a modal UIKit dialog, winit's run-loop
// observers must stay out of the way: the dialog is opened from inside an
// egui frame (a winit user callback), where advancing the state machine is a
// fatal winit error ("`ProcessingRedraws` happened unexpectedly").
extern void rynthvx_winit_ios_set_nested_run_loop_pump(bool active);

typedef NS_ENUM(int, RynthvxPickMode) {
    RynthvxPickModeOneFile = 0,
    RynthvxPickModeFiles = 1,
    RynthvxPickModeFolder = 2,
    RynthvxPickModeSave = 3,
};

static const NSTimeInterval RynthvxDialogTimeout = 600.0;
// If UIKit never actually presents the dialog there is no delegate callback to
// wait for. Bail out instead of leaving the app frozen for the full timeout.
static const NSTimeInterval RynthvxPresentationWatchdog = 15.0;

static NSString *RynthvxDocumentsPath(void);

// Diagnostics for native dialogs. Release builds have no console, and the
// picker failures only happen on the device, so every presentation step is
// appended to Documents/rynthvx-dialogs.log where the Files app can reach it.
static void RynthvxDialogLog(NSString *format, ...) {
    va_list arguments;
    va_start(arguments, format);
    NSString *message = [[NSString alloc] initWithFormat:format arguments:arguments];
    va_end(arguments);
    NSString *line = [NSString stringWithFormat:@"[%.0f] %@\n",
                      [[NSDate date] timeIntervalSince1970], message];
    NSLog(@"[rynthvx-dialog] %@", message);
    NSString *documents = RynthvxDocumentsPath();
    if (!documents) {
        return;
    }
    @synchronized([NSFileHandle class]) {
        NSString *path = [documents stringByAppendingPathComponent:@"rynthvx-dialogs.log"];
        NSFileHandle *handle = [NSFileHandle fileHandleForWritingAtPath:path];
        if (!handle) {
            [line writeToFile:path atomically:YES encoding:NSUTF8StringEncoding error:nil];
            return;
        }
        [handle seekToEndOfFile];
        [handle writeData:[line dataUsingEncoding:NSUTF8StringEncoding]];
        [handle closeFile];
    }
}

static NSString *RynthvxDocumentsPath(void) {
    NSURL *url = [[NSFileManager defaultManager] URLsForDirectory:NSDocumentDirectory
                                                      inDomains:NSUserDomainMask].firstObject;
    return url.path;
}

static UIViewController *RynthvxTopViewController(void) {
    UIWindow *window = nil;
    // LiveContainer can expose more than one key window/scene to the guest
    // process. Presenting on anything other than winit's own window can leave
    // the picker invisible while Rust waits for its delegate callback.
    Class winitWindowClass = NSClassFromString(@"WinitUIWindow");
    if (winitWindowClass) {
        for (UIScene *scene in UIApplication.sharedApplication.connectedScenes) {
            if (![scene isKindOfClass:[UIWindowScene class]]) {
                continue;
            }
            for (UIWindow *candidate in ((UIWindowScene *)scene).windows) {
                if ([candidate isKindOfClass:winitWindowClass]) {
                    window = candidate;
                    if (candidate.isKeyWindow) {
                        break;
                    }
                }
            }
            if (window.isKeyWindow) {
                break;
            }
        }
    }
    for (UIScene *scene in UIApplication.sharedApplication.connectedScenes) {
        if (window) {
            break;
        }
        if (![scene isKindOfClass:[UIWindowScene class]]) {
            continue;
        }
        for (UIWindow *candidate in ((UIWindowScene *)scene).windows) {
            if (candidate.isKeyWindow) {
                window = candidate;
                break;
            }
        }
    }
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
    if (!window) {
        for (UIWindow *candidate in UIApplication.sharedApplication.windows) {
            if (candidate.isKeyWindow) {
                window = candidate;
                break;
            }
        }
    }
    if (!window) {
        window = UIApplication.sharedApplication.windows.firstObject;
    }
#pragma clang diagnostic pop
    UIViewController *controller = window.rootViewController;
    while (controller.presentedViewController) {
        controller = controller.presentedViewController;
    }
    return controller;
}

// Presents a modal UIKit dialog and blocks until `isFinished` reports a result.
//
// The presentation itself is deferred to the next main-run-loop turn: calling
// `presentViewController:` synchronously from inside `drawRect:` (which is where
// the egui frame runs) can leave UIKit without ever completing the transition,
// so no delegate callback arrives and the synchronous wait would hang.
static void RynthvxPresentAndWait(UIViewController *presenter,
                                  UIViewController *dialog,
                                  NSString *label,
                                  BOOL (^isFinished)(void)) {
    __block BOOL abandoned = NO;
    __block BOOL transitionDone = NO;
    RynthvxDialogLog(@"%@: scheduling presentation on %@ (window=%@, already presented=%@)",
                     label, presenter, presenter.view.window, presenter.presentedViewController);
    dispatch_async(dispatch_get_main_queue(), ^{
        if (abandoned) {
            RynthvxDialogLog(@"%@: presentation skipped, caller already gave up", label);
            return;
        }
        RynthvxDialogLog(@"%@: presenting now", label);
        [presenter presentViewController:dialog animated:YES completion:^{
            transitionDone = YES;
            RynthvxDialogLog(@"%@: presentation completed", label);
        }];
    });

    // The dialog was opened synchronously from inside a winit callback (the
    // egui frame being drawn). Pause winit's run-loop observers for the nested
    // pump; otherwise they try to start the next redraw/poll cycle while winit
    // is still in `InUserCallback`, which panics the process.
    rynthvx_winit_ios_set_nested_run_loop_pump(true);
    NSDate *deadline = [NSDate dateWithTimeIntervalSinceNow:RynthvxDialogTimeout];
    NSDate *watchdog = [NSDate dateWithTimeIntervalSinceNow:RynthvxPresentationWatchdog];
    NSDate *nextLog = [NSDate dateWithTimeIntervalSinceNow:5.0];
    BOOL presented = NO;
    while (!isFinished() && deadline.timeIntervalSinceNow > 0) {
        @autoreleasepool {
            // Pump both modes UIKit uses. A dialog's buttons and scrolling run
            // their touch tracking in UITrackingRunLoopMode, so waiting in
            // NSDefaultRunLoopMode alone can leave a visible picker unable to
            // deliver its Cancel/Open actions.
            NSRunLoop *runLoop = [NSRunLoop currentRunLoop];
            BOOL handled = [runLoop runMode:NSDefaultRunLoopMode
                                 beforeDate:[NSDate dateWithTimeIntervalSinceNow:0.01]];
            BOOL tracked = [runLoop runMode:UITrackingRunLoopMode
                                 beforeDate:[NSDate dateWithTimeIntervalSinceNow:0.01]];
            if (!handled && !tracked) {
                // No source fired (e.g. nothing presented yet): avoid a busy
                // spin that would starve the rest of the process.
                [NSThread sleepForTimeInterval:0.005];
            }
            presented = presented || dialog.presentingViewController != nil;
            // A presentation that never completes means the run loop is being
            // pumped from inside a frame CoreAnimation still needs (e.g. a
            // picker opened synchronously from drawRect:). Give up rather than
            // freezing the app for the whole dialog timeout.
            if (!transitionDone && watchdog.timeIntervalSinceNow <= 0) {
                RynthvxDialogLog(@"%@: presentation never completed (presented=%d), giving up",
                                 label, presented);
                abandoned = YES;
                break;
            }
            if (nextLog.timeIntervalSinceNow <= 0) {
                RynthvxDialogLog(@"%@: still waiting (presented=%d, transition done=%d, presenting=%@)",
                                 label, presented, transitionDone, dialog.presentingViewController);
                nextLog = [NSDate dateWithTimeIntervalSinceNow:5.0];
            }
        }
    }
    RynthvxDialogLog(@"%@: wait finished (finished=%d, presented=%d, abandoned=%d)",
                     label, isFinished(), presented, abandoned);
    rynthvx_winit_ios_set_nested_run_loop_pump(false);
    // Ensure events that arrived during the pump are picked up as soon as
    // the outer run loop gets control back.
    CFRunLoopWakeUp(CFRunLoopGetMain());
}

static char *RynthvxCopyUTF8(NSString *string) {
    if (!string) {
        return NULL;
    }
    const char *utf8 = string.UTF8String;
    return utf8 ? strdup(utf8) : NULL;
}

void rynthvx_ios_free_string(char *string) {
    free(string);
}

@interface RynthvxDocumentPickerDelegate : NSObject <UIDocumentPickerDelegate>
@property(nonatomic, copy) NSArray<NSURL *> *pickedURLs;
@property(nonatomic, assign) BOOL finished;
@end

@implementation RynthvxDocumentPickerDelegate

- (void)documentPicker:(UIDocumentPickerViewController *)controller
didPickDocumentsAtURLs:(NSArray<NSURL *> *)urls {
    RynthvxDialogLog(@"picker: picked %lu item(s)", (unsigned long)urls.count);
    self.pickedURLs = urls;
    self.finished = YES;
}

- (void)documentPickerWasCancelled:(UIDocumentPickerViewController *)controller {
    RynthvxDialogLog(@"picker: cancelled");
    self.finished = YES;
}

@end

// Copies a picked item into Documents/Imports/<uuid>/<name> and returns the
// new path. Items already inside the app's Documents folder are returned
// unchanged. Returns nil (and fills `error`, when provided) on failure.
static NSString *RynthvxImportPickedURL(NSURL *url, NSError **error) {
    NSString *documents = RynthvxDocumentsPath();
    if (!documents) {
        return nil;
    }
    NSString *source = url.path;
    if (!source) {
        return nil;
    }
    if ([source hasPrefix:[documents stringByAppendingString:@"/"]]) {
        return source;
    }
    BOOL scoped = [url startAccessingSecurityScopedResource];
    NSFileManager *manager = [NSFileManager defaultManager];
    NSString *imports = [documents stringByAppendingPathComponent:@"Imports"];
    NSString *folder = [imports stringByAppendingPathComponent:[NSUUID UUID].UUIDString];
    NSString *destination = nil;
    NSError *createError = nil;
    if ([manager createDirectoryAtPath:folder
           withIntermediateDirectories:YES
                            attributes:nil
                                 error:&createError]) {
        NSString *name = source.lastPathComponent;
        if (name.length == 0) {
            name = @"Imported";
        }
        NSString *target = [folder stringByAppendingPathComponent:name];
        if ([manager copyItemAtPath:source toPath:target error:error]) {
            destination = target;
        }
    } else if (error) {
        *error = createError;
    }
    if (scoped) {
        [url stopAccessingSecurityScopedResource];
    }
    return destination;
}

static NSArray<UTType *> *RynthvxContentTypes(int mode, NSString *extensionList) {
    NSMutableArray<UTType *> *types = [NSMutableArray array];
    if (mode == RynthvxPickModeFolder) {
        [types addObject:UTTypeFolder];
        return types;
    }
    NSCharacterSet *trim = [NSCharacterSet whitespaceAndNewlineCharacterSet];
    for (NSString *raw in [extensionList componentsSeparatedByString:@","]) {
        NSString *extension = [raw stringByTrimmingCharactersInSet:trim];
        if (extension.length == 0 || [extension isEqualToString:@"*"]) {
            continue;
        }
        UTType *type = [UTType typeWithFilenameExtension:extension];
        if (!type) {
            type = UTTypeData;
        }
        if (![types containsObject:type]) {
            [types addObject:type];
        }
    }
    if (types.count == 0) {
        [types addObject:UTTypeItem];
    }
    return types;
}

// Shows a save dialog: asks for a file name, then returns a path inside the
// app's Documents folder. Returns NULL when cancelled. Main thread only.
static char *RynthvxPickSavePath(NSString *title,
                                 NSString *startDirectory,
                                 NSString *suggestedName) {
    @autoreleasepool {
        UIViewController *presenter = RynthvxTopViewController();
        if (!presenter) {
            return NULL;
        }
        __block NSString *result = nil;
        __block BOOL done = NO;
        NSString *alertTitle = title.length > 0 ? title : @"Save";
        UIAlertController *alert = [UIAlertController alertControllerWithTitle:alertTitle
                                                                       message:nil
                                                                preferredStyle:UIAlertControllerStyleAlert];
        [alert addTextFieldWithConfigurationHandler:^(UITextField *field) {
            field.text = suggestedName ?: @"";
            field.clearButtonMode = UITextFieldViewModeWhileEditing;
            field.autocapitalizationType = UITextAutocapitalizationTypeNone;
            field.autocorrectionType = UITextAutocorrectionTypeNo;
        }];
        [alert addAction:[UIAlertAction actionWithTitle:@"Cancel"
                                                  style:UIAlertActionStyleCancel
                                                handler:^(UIAlertAction *action) {
            done = YES;
        }]];
        [alert addAction:[UIAlertAction actionWithTitle:@"Save"
                                                  style:UIAlertActionStyleDefault
                                                handler:^(UIAlertAction *action) {
            NSString *name = alert.textFields.firstObject.text ?: @"";
            name = [name stringByTrimmingCharactersInSet:[NSCharacterSet whitespaceAndNewlineCharacterSet]];
            name = [name stringByReplacingOccurrencesOfString:@"/" withString:@"_"];
            name = [name stringByReplacingOccurrencesOfString:@":" withString:@"_"];
            if (name.length == 0 || [name isEqualToString:@"."] || [name isEqualToString:@".."]) {
                done = YES;
                return;
            }
            NSString *documents = RynthvxDocumentsPath();
            if (!documents) {
                done = YES;
                return;
            }
            NSString *directory = [documents stringByAppendingPathComponent:@"Exports"];
            if (startDirectory.length > 0 &&
                [startDirectory hasPrefix:[documents stringByAppendingString:@"/"]]) {
                BOOL isDirectory = NO;
                if ([[NSFileManager defaultManager] fileExistsAtPath:startDirectory
                                                         isDirectory:&isDirectory] &&
                    isDirectory) {
                    directory = startDirectory;
                }
            }
            NSError *error = nil;
            if ([[NSFileManager defaultManager] createDirectoryAtPath:directory
                                          withIntermediateDirectories:YES
                                                           attributes:nil
                                                                error:&error]) {
                result = [directory stringByAppendingPathComponent:name];
            } else {
                NSLog(@"[rynthvx-ios] cannot create save folder %@: %@", directory, error);
            }
            done = YES;
        }]];
        RynthvxPresentAndWait(presenter, alert, @"save", ^BOOL {
            return done;
        });
        if (!done) {
            [presenter dismissViewControllerAnimated:NO completion:nil];
        }
        return RynthvxCopyUTF8(result);
    }
}

// Main-thread implementation of rynthvx_ios_pick_paths.
static char *RynthvxPickPathsMain(int mode,
                                  const char *title,
                                  const char *extensions,
                                  const char *start_directory,
                                  const char *suggested_name) {
    @autoreleasepool {
        NSString *titleString = title ? [NSString stringWithUTF8String:title] : @"";
        NSString *extensionList = extensions ? [NSString stringWithUTF8String:extensions] : @"";
        NSString *startDirectory = start_directory ? [NSString stringWithUTF8String:start_directory] : @"";
        NSString *suggestedName = suggested_name ? [NSString stringWithUTF8String:suggested_name] : @"";
        if (mode == RynthvxPickModeSave) {
            return RynthvxPickSavePath(titleString ?: @"", startDirectory ?: @"", suggestedName ?: @"");
        }
        UIViewController *presenter = RynthvxTopViewController();
        if (!presenter) {
            RynthvxDialogLog(@"pick(mode=%d): no presenter view controller found", mode);
            return NULL;
        }
        NSArray<UTType *> *types = RynthvxContentTypes(mode, extensionList ?: @"");
        UIDocumentPickerViewController *picker = nil;
        if (mode == RynthvxPickModeFolder) {
            picker = [[UIDocumentPickerViewController alloc] initForOpeningContentTypes:types
                                                                                asCopy:NO];
        } else {
            picker = [[UIDocumentPickerViewController alloc] initForOpeningContentTypes:types
                                                                                asCopy:YES];
        }
        picker.allowsMultipleSelection = (mode == RynthvxPickModeFiles);
        RynthvxDocumentPickerDelegate *delegate = [[RynthvxDocumentPickerDelegate alloc] init];
        picker.delegate = delegate;
        RynthvxPresentAndWait(presenter, picker, [NSString stringWithFormat:@"pick(mode=%d)", mode], ^BOOL {
            return delegate.finished;
        });
        NSArray<NSURL *> *picked = delegate.pickedURLs;
        if (!delegate.finished && presenter.presentedViewController == picker) {
            [presenter dismissViewControllerAnimated:NO completion:nil];
        }
        if (picked.count == 0) {
            return NULL;
        }
        RynthvxDialogLog(@"pick(mode=%d): importing %lu item(s)", mode, (unsigned long)picked.count);
        NSMutableArray<NSString *> *paths = [NSMutableArray array];
        for (NSURL *url in picked) {
            NSError *error = nil;
            NSString *path = RynthvxImportPickedURL(url, &error);
            if (path) {
                [paths addObject:path];
            } else {
                NSLog(@"[rynthvx-ios] cannot import %@: %@", url.lastPathComponent, error);
            }
        }
        if (paths.count == 0) {
            return NULL;
        }
        return RynthvxCopyUTF8([paths componentsJoinedByString:@"\n"]);
    }
}

// mode: 0 = one file, 1 = multiple files, 2 = folder, 3 = save.
// Returns NULL when cancelled or when no UI is available; otherwise a UTF-8
// string holding one absolute path (or newline-separated paths for mode 1).
// Free the result with rynthvx_ios_free_string. Safe to call from any thread.
char *rynthvx_ios_pick_paths(int mode,
                             const char *title,
                             const char *extensions,
                             const char *start_directory,
                             const char *suggested_name) {
    if ([NSThread isMainThread]) {
        return RynthvxPickPathsMain(mode, title, extensions, start_directory, suggested_name);
    }
    __block char *result = NULL;
    dispatch_sync(dispatch_get_main_queue(), ^{
        result = RynthvxPickPathsMain(mode, title, extensions, start_directory, suggested_name);
    });
    return result;
}

// Main-thread implementation of rynthvx_ios_message.
static int RynthvxMessageMain(const char *title,
                              const char *description,
                              const char *const *labels,
                              int label_count) {
    if (label_count <= 0 || !labels) {
        return -1;
    }
    @autoreleasepool {
        UIViewController *presenter = RynthvxTopViewController();
        if (!presenter) {
            return -1;
        }
        NSString *titleString = title ? [NSString stringWithUTF8String:title] : nil;
        NSString *descriptionString = description ? [NSString stringWithUTF8String:description] : nil;
        __block int chosen = -1;
        __block BOOL done = NO;
        UIAlertController *alert = [UIAlertController alertControllerWithTitle:titleString
                                                                       message:descriptionString
                                                                preferredStyle:UIAlertControllerStyleAlert];
        for (int index = 0; index < label_count; index++) {
            NSString *label = labels[index] ? [NSString stringWithUTF8String:labels[index]] : @"";
            UIAlertActionStyle style = UIAlertActionStyleDefault;
            if (label_count > 1 &&
                ([label caseInsensitiveCompare:@"Cancel"] == NSOrderedSame ||
                 [label caseInsensitiveCompare:@"Close"] == NSOrderedSame)) {
                style = UIAlertActionStyleCancel;
            }
            [alert addAction:[UIAlertAction actionWithTitle:label
                                                      style:style
                                                    handler:^(UIAlertAction *action) {
                RynthvxDialogLog(@"message: chose %d (%@)", index, label);
                chosen = index;
                done = YES;
            }]];
        }
        RynthvxPresentAndWait(presenter, alert, @"message", ^BOOL {
            return done;
        });
        if (!done) {
            [presenter dismissViewControllerAnimated:NO completion:nil];
        }
        return chosen;
    }
}

// Shows an alert with the given buttons (labels in display order) and returns
// the index of the button that was tapped, or -1 if the dialog was dismissed
// without a choice. Safe to call from any thread.
int rynthvx_ios_message(const char *title,
                        const char *description,
                        const char *const *labels,
                        int label_count) {
    if ([NSThread isMainThread]) {
        return RynthvxMessageMain(title, description, labels, label_count);
    }
    __block int chosen = -1;
    dispatch_sync(dispatch_get_main_queue(), ^{
        chosen = RynthvxMessageMain(title, description, labels, label_count);
    });
    return chosen;
}

static char *RynthvxClipboardGetMain(void) {
    @autoreleasepool {
        return RynthvxCopyUTF8(UIPasteboard.generalPasteboard.string);
    }
}

static void RynthvxClipboardSetMain(const char *text) {
    @autoreleasepool {
        NSString *value = text ? [NSString stringWithUTF8String:text] : nil;
        UIPasteboard.generalPasteboard.string = value ?: @"";
    }
}

char *rynthvx_ios_clipboard_get(void) {
    if ([NSThread isMainThread]) {
        return RynthvxClipboardGetMain();
    }
    __block char *result = NULL;
    dispatch_sync(dispatch_get_main_queue(), ^{
        result = RynthvxClipboardGetMain();
    });
    return result;
}

void rynthvx_ios_clipboard_set(const char *text) {
    if ([NSThread isMainThread]) {
        RynthvxClipboardSetMain(text);
        return;
    }
    dispatch_sync(dispatch_get_main_queue(), ^{
        RynthvxClipboardSetMain(text);
    });
}
