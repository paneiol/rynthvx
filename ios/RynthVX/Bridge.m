// Native iOS bridge for dialogs and the clipboard.
//
// The Rust app (src/dialogs.rs, src/os_clipboard.rs) calls these C functions.
// rfd has no iOS backend and arboard has no iOS backend, so the desktop
// equivalents are replaced with UIKit presentations on the main thread:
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
// Threading model (see src/app/native_dialogs.rs):
//
//   Dialogs are requested from a WORKER thread. The worker dispatches the
//   presentation to the main queue and then waits on a dispatch_semaphore_t.
//   The main thread presents immediately and stays inside the normal
//   UIApplication run loop, so UIKit can animate, complete the transition and
//   deliver delegate callbacks, which signal the semaphore. No nested run
//   loop is pumped anywhere.
//
//   Two earlier designs failed on the device and are documented here so they
//   are not tried again:
//     * Presenting synchronously from the UI thread: the egui frame runs
//       inside drawRect:, so blocking it with a nested run loop stops
//       CoreAnimation from finishing the very frame UIKit needs to complete
//       the presentation. The transition never completes and no delegate
//       callback arrives (the app looks frozen).
//     * dispatch_sync to the main queue followed by dispatch_async for the
//       presentation: the main queue is serial, so the deferred block cannot
//       run until the synchronous block returns, which never happens while
//       it waits for the dialog ("presenting now" is never logged).
//
//   Calling a picker synchronously on the MAIN thread is therefore rejected
//   with a log line instead of a hang; the app uses worker threads
//   everywhere (App::pick_async).

#import "BridgeInternal.h"
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#import <CoreFoundation/CoreFoundation.h>
#import <CoreText/CoreText.h>
#import <dispatch/dispatch.h>
#import <objc/runtime.h>
#import <stdarg.h>
#import <stdbool.h>
#import <stdlib.h>
#import <string.h>

typedef NS_ENUM(int, RynthvxPickMode) {
    RynthvxPickModeOneFile = 0,
    RynthvxPickModeFiles = 1,
    RynthvxPickModeFolder = 2,
    RynthvxPickModeSave = 3,
};

static const NSTimeInterval RynthvxDialogTimeout = 600.0;

static NSString *RynthvxDocumentsPath(void);

// Diagnostics for native dialogs. Release builds have no console, and the
// picker failures only happen on the device, so every presentation step is
// appended to Documents/rynthvx-dialogs.log where the Files app can reach it.
void RynthvxDialogLog(NSString *format, ...) {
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

UIWindow *RynthvxAppWindow(void) {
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
    return window;
}

static UIViewController *RynthvxTopViewController(void) {
    UIViewController *controller = RynthvxAppWindow().rootViewController;
    while (controller.presentedViewController) {
        controller = controller.presentedViewController;
    }
    return controller;
}

char *RynthvxCopyUTF8(NSString *string) {
    if (!string) {
        return NULL;
    }
    const char *utf8 = string.UTF8String;
    return utf8 ? strdup(utf8) : NULL;
}

void rynthvx_ios_free_string(char *string) {
    free(string);
}

// Returns "<font file path>\n<PostScript name>" for the installed system font
// used to draw Japanese text (kana and kanji), or NULL when none is found.
// CoreText owns font discovery; the Rust side picks the matching face inside a
// .ttc collection. Free the result with rynthvx_ios_free_string.
char *rynthvx_ios_cjk_font_info(void) {
    @autoreleasepool {
        NSArray<NSString *> *candidates = @[
            @"HiraginoSans-W3",
            @"Hiragino Sans",
            @"HiraKakuProN-W3",
            @"HiraginoSansGB-W3",
            @"Hiragino Sans GB",
            @"PingFangSC-Regular",
            @"PingFang SC",
            @"STHeitiSC-Light",
        ];
        // Hiragana, kanji, katakana, prolonged sound mark.
        const UniChar sample[] = {0x3042, 0x6f22, 0x30a2, 0x30fc};
        CGGlyph glyphs[4] = {0};
        for (NSString *name in candidates) {
            CTFontRef font = CTFontCreateWithName((__bridge CFStringRef)name, 16.0, NULL);
            if (!font) {
                continue;
            }
            BOOL covers = CTFontGetGlyphsForCharacters(font, sample, glyphs, 4);
            if (!covers) {
                CFRelease(font);
                continue;
            }
            CFURLRef url = (CFURLRef)CTFontCopyAttribute(font, kCTFontURLAttribute);
            NSString *postscript = CFBridgingRelease(CTFontCopyPostScriptName(font));
            CFRelease(font);
            NSString *path = url
                ? CFBridgingRelease(CFURLCopyFileSystemPath(url, kCFURLPOSIXPathStyle))
                : nil;
            if (url) {
                CFRelease(url);
            }
            if (path.length == 0 || postscript.length == 0) {
                continue;
            }
            RynthvxDialogLog(@"font: %@ -> %@ (%@)", name, postscript, path);
            return RynthvxCopyUTF8([NSString stringWithFormat:@"%@\n%@", path, postscript]);
        }
        RynthvxDialogLog(@"font: no system Japanese font found");
        return NULL;
    }
}

// MARK: - Document picker

@interface RynthvxDocumentPickerDelegate : NSObject <UIDocumentPickerDelegate>
@property(nonatomic, copy) void (^onPick)(NSArray<NSURL *> *urls);
@property(nonatomic, strong) dispatch_semaphore_t completion;
@end

@implementation RynthvxDocumentPickerDelegate

- (void)documentPicker:(UIDocumentPickerViewController *)controller
didPickDocumentsAtURLs:(NSArray<NSURL *> *)urls {
    RynthvxDialogLog(@"picker: picked %lu item(s)", (unsigned long)urls.count);
    if (self.onPick) {
        self.onPick(urls);
    }
    dispatch_semaphore_signal(self.completion);
}

- (void)documentPickerWasCancelled:(UIDocumentPickerViewController *)controller {
    RynthvxDialogLog(@"picker: cancelled");
    dispatch_semaphore_signal(self.completion);
}

@end

static char RynthvxPickerDelegateKey;

// Copies a picked item into Documents/Imports/<uuid>/<name> and returns the
// new path. Items already inside the app's Documents folder are returned
// unchanged. Returns nil (and fills `error`, when provided) on failure.
// Runs on the worker thread, so large imports do not stall the UI.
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

// MARK: - Folder bookmarks (external disks)

// Folders picked outside the app (external disks, iCloud Drive, other
// providers) are not copied. Access is kept through a security-scoped
// bookmark stored in NSUserDefaults (original path -> bookmark data). The
// bookmarks are restored at launch, and resolved again whenever the library
// rescans, so a drive that remounted at a different path is still found.
static NSString *const RynthvxBookmarksKey = @"RynthvxFolderBookmarks";

// Original picked path -> resolved folder URL whose security scope is open.
static NSMutableDictionary<NSString *, NSURL *> *RynthvxAccessedFolders(void) {
    static NSMutableDictionary<NSString *, NSURL *> *folders;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        folders = [NSMutableDictionary dictionary];
    });
    return folders;
}

// Folders whose bookmark failed to resolve and was already logged.
static NSMutableDictionary<NSString *, NSNumber *> *RynthvxFailedFolders(void) {
    static NSMutableDictionary<NSString *, NSNumber *> *failed;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        failed = [NSMutableDictionary dictionary];
    });
    return failed;
}

static NSData *RynthvxBookmarkData(NSString *path) {
    return [[NSUserDefaults standardUserDefaults] dictionaryForKey:RynthvxBookmarksKey][path];
}

static void RynthvxStoreBookmark(NSString *path, NSData *data) {
    @synchronized(RynthvxAccessedFolders()) {
        NSUserDefaults *defaults = [NSUserDefaults standardUserDefaults];
        NSMutableDictionary *bookmarks =
            [([defaults dictionaryForKey:RynthvxBookmarksKey] ?: @{}) mutableCopy];
        bookmarks[path] = data;
        [defaults setObject:bookmarks forKey:RynthvxBookmarksKey];
        [defaults synchronize];
    }
}

// Resolves the saved bookmark for `path`, opens its security scope (closing a
// previous URL for the same folder if the drive remounted elsewhere) and
// returns the current URL. Returns nil when no bookmark is stored for `path`.
static NSURL *RynthvxOpenBookmarkedFolder(NSString *path) {
    NSData *data = nil;
    @synchronized(RynthvxAccessedFolders()) {
        data = RynthvxBookmarkData(path);
    }
    if (!data) {
        return nil;
    }
    BOOL stale = NO;
    NSError *error = nil;
    NSURL *url = [NSURL URLByResolvingBookmarkData:data
                                           options:0
                                     relativeToURL:nil
                               bookmarkDataIsStale:&stale
                                             error:&error];
    if (!url) {
        // Log a failure once per folder; retries stay quiet until it recovers.
        BOOL firstFailure = NO;
        @synchronized(RynthvxFailedFolders()) {
            if (!RynthvxFailedFolders()[path]) {
                RynthvxFailedFolders()[path] = @YES;
                firstFailure = YES;
            }
        }
        if (firstFailure) {
            RynthvxDialogLog(@"bookmark: cannot resolve %@: %@ (further retries not logged)",
                             path, error);
        }
        return nil;
    }
    @synchronized(RynthvxFailedFolders()) {
        [RynthvxFailedFolders() removeObjectForKey:path];
    }
    @synchronized(RynthvxAccessedFolders()) {
        NSURL *open = RynthvxAccessedFolders()[path];
        if (!open || ![open.path isEqualToString:url.path]) {
            if (open) {
                [open stopAccessingSecurityScopedResource];
            }
            if ([url startAccessingSecurityScopedResource]) {
                RynthvxAccessedFolders()[path] = url;
            }
        }
    }
    if (stale) {
        NSData *fresh = [url bookmarkDataWithOptions:0
                      includingResourceValuesForKeys:nil
                                       relativeToURL:nil
                                               error:nil];
        if (fresh) {
            RynthvxStoreBookmark(path, fresh);
        }
    }
    return url;
}

// Starts access to a picked folder, keeps it open for the life of the process
// and saves a bookmark so the folder stays readable after a restart.
static NSString *RynthvxLinkPickedFolder(NSURL *url, NSError **error) {
    NSString *path = url.path;
    if (!path) {
        return nil;
    }
    BOOL scoped = [url startAccessingSecurityScopedResource];
    NSData *bookmark = [url bookmarkDataWithOptions:0
                     includingResourceValuesForKeys:nil
                                      relativeToURL:nil
                                              error:error];
    if (!bookmark) {
        if (scoped) {
            [url stopAccessingSecurityScopedResource];
        }
        return nil;
    }
    RynthvxStoreBookmark(path, bookmark);
    @synchronized(RynthvxAccessedFolders()) {
        NSURL *open = RynthvxAccessedFolders()[path];
        if (scoped) {
            if (open && open != url) {
                [open stopAccessingSecurityScopedResource];
            }
            RynthvxAccessedFolders()[path] = url;
        }
    }
    return path;
}

// Re-opens access to every saved folder. Safe to call repeatedly; the library
// calls it before each scan so a remounted drive is resolved again.
void rynthvx_ios_restore_folder_access(void) {
    @autoreleasepool {
        NSDictionary<NSString *, NSData *> *bookmarks =
            [[NSUserDefaults standardUserDefaults] dictionaryForKey:RynthvxBookmarksKey];
        for (NSString *path in bookmarks) {
            NSURL *url = RynthvxOpenBookmarkedFolder(path);
            if (url) {
                RynthvxDialogLog(@"bookmark: restored %@", url.path);
            }
        }
    }
}

// Current on-disk path of a saved folder (the drive may have remounted at a
// different path), or NULL when `path` has no saved bookmark. Free with
// rynthvx_ios_free_string.
char *rynthvx_ios_resolved_folder_path(const char *path) {
    if (!path) {
        return NULL;
    }
    @autoreleasepool {
        NSString *key = [NSString stringWithUTF8String:path];
        if (!key) {
            return NULL;
        }
        NSURL *url = RynthvxOpenBookmarkedFolder(key);
        return url ? RynthvxCopyUTF8(url.path) : NULL;
    }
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

// MARK: - Presentation (main thread)

// Presents the document picker immediately on the main thread. The delegate
// signals `completion`; the picked URLs are collected into `result`.
static void RynthvxPresentPicker(int mode,
                                 NSString *extensionList,
                                 dispatch_semaphore_t completion,
                                 NSArray<NSURL *> *__strong *result) {
    @autoreleasepool {
        NSString *label = [NSString stringWithFormat:@"pick(mode=%d)", mode];
        UIViewController *presenter = RynthvxTopViewController();
        if (!presenter) {
            RynthvxDialogLog(@"%@: no presenter view controller found", label);
            dispatch_semaphore_signal(completion);
            return;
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
        delegate.completion = completion;
        picker.delegate = delegate;
        // The picker delegate property is weak; keep the delegate alive for as
        // long as the picker itself.
        objc_setAssociatedObject(picker, &RynthvxPickerDelegateKey, delegate,
                                 OBJC_ASSOCIATION_RETAIN_NONATOMIC);
        delegate.onPick = ^(NSArray<NSURL *> *urls) {
            *result = urls;
        };
        RynthvxDialogLog(@"%@: presenting on %@ (window=%@, already presented=%@)",
                         label, presenter, presenter.view.window, presenter.presentedViewController);
        [presenter presentViewController:picker animated:YES completion:^{
            RynthvxDialogLog(@"%@: presentation completed", label);
        }];
    }
}

// MARK: - Save dialog (main thread)

static void RynthvxPresentSaveDialog(NSString *title,
                                     NSString *startDirectory,
                                     NSString *suggestedName,
                                     dispatch_semaphore_t completion,
                                     NSString *__strong *result) {
    @autoreleasepool {
        UIViewController *presenter = RynthvxTopViewController();
        if (!presenter) {
            RynthvxDialogLog(@"save: no presenter view controller found");
            dispatch_semaphore_signal(completion);
            return;
        }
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
            RynthvxDialogLog(@"save: cancelled");
            dispatch_semaphore_signal(completion);
        }]];
        [alert addAction:[UIAlertAction actionWithTitle:@"Save"
                                                  style:UIAlertActionStyleDefault
                                                handler:^(UIAlertAction *action) {
            NSString *name = alert.textFields.firstObject.text ?: @"";
            name = [name stringByTrimmingCharactersInSet:[NSCharacterSet whitespaceAndNewlineCharacterSet]];
            name = [name stringByReplacingOccurrencesOfString:@"/" withString:@"_"];
            name = [name stringByReplacingOccurrencesOfString:@":" withString:@"_"];
            if (name.length == 0 || [name isEqualToString:@"."] || [name isEqualToString:@".."]) {
                RynthvxDialogLog(@"save: empty name");
                dispatch_semaphore_signal(completion);
                return;
            }
            NSString *documents = RynthvxDocumentsPath();
            if (!documents) {
                dispatch_semaphore_signal(completion);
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
                *result = [directory stringByAppendingPathComponent:name];
                RynthvxDialogLog(@"save: %@", *result);
            } else {
                RynthvxDialogLog(@"save: cannot create %@: %@", directory, error);
            }
            dispatch_semaphore_signal(completion);
        }]];
        RynthvxDialogLog(@"save: presenting on %@", presenter);
        [presenter presentViewController:alert animated:YES completion:^{
            RynthvxDialogLog(@"save: presentation completed");
        }];
    }
}

// MARK: - Message dialog (main thread)

static void RynthvxPresentMessage(NSString *title,
                                  NSString *description,
                                  NSArray<NSString *> *labels,
                                  dispatch_semaphore_t completion,
                                  NSInteger *chosen) {
    @autoreleasepool {
        UIViewController *presenter = RynthvxTopViewController();
        if (!presenter) {
            RynthvxDialogLog(@"message: no presenter view controller found");
            dispatch_semaphore_signal(completion);
            return;
        }
        UIAlertController *alert = [UIAlertController alertControllerWithTitle:title
                                                                       message:description
                                                                preferredStyle:UIAlertControllerStyleAlert];
        for (NSUInteger index = 0; index < labels.count; index++) {
            NSString *label = labels[index];
            UIAlertActionStyle style = UIAlertActionStyleDefault;
            if (labels.count > 1 &&
                ([label caseInsensitiveCompare:@"Cancel"] == NSOrderedSame ||
                 [label caseInsensitiveCompare:@"Close"] == NSOrderedSame)) {
                style = UIAlertActionStyleCancel;
            }
            [alert addAction:[UIAlertAction actionWithTitle:label
                                                      style:style
                                                    handler:^(UIAlertAction *action) {
                RynthvxDialogLog(@"message: chose %lu (%@)", (unsigned long)index, label);
                *chosen = (NSInteger)index;
                dispatch_semaphore_signal(completion);
            }]];
        }
        RynthvxDialogLog(@"message: presenting on %@", presenter);
        [presenter presentViewController:alert animated:YES completion:^{
            RynthvxDialogLog(@"message: presentation completed");
        }];
    }
}

// MARK: - Public C entry points (worker threads)

static BOOL RynthvxWait(dispatch_semaphore_t completion, NSString *label) {
    dispatch_time_t deadline = dispatch_time(DISPATCH_TIME_NOW,
                                             (int64_t)(RynthvxDialogTimeout * NSEC_PER_SEC));
    if (dispatch_semaphore_wait(completion, deadline) == 0) {
        RynthvxDialogLog(@"%@: finished", label);
        return YES;
    }
    RynthvxDialogLog(@"%@: timed out waiting for the user", label);
    return NO;
}

// mode: 0 = one file, 1 = multiple files, 2 = folder, 3 = save.
// Returns NULL when cancelled or when no UI is available; otherwise a UTF-8
// string holding one absolute path (or newline-separated paths for mode 1).
// Free the result with rynthvx_ios_free_string. Must be called from a worker
// thread; the main thread variant is rejected to avoid freezing the UI.
char *rynthvx_ios_pick_paths(int mode,
                             const char *title,
                             const char *extensions,
                             const char *start_directory,
                             const char *suggested_name) {
    if ([NSThread isMainThread]) {
        RynthvxDialogLog(@"pick(mode=%d): rejected synchronous main-thread picker; use a worker thread", mode);
        return NULL;
    }
    @autoreleasepool {
        NSString *titleString = title ? [NSString stringWithUTF8String:title] : @"";
        NSString *extensionList = extensions ? [NSString stringWithUTF8String:extensions] : @"";
        NSString *startDirectory = start_directory ? [NSString stringWithUTF8String:start_directory] : @"";
        NSString *suggestedName = suggested_name ? [NSString stringWithUTF8String:suggested_name] : @"";
        dispatch_semaphore_t completion = dispatch_semaphore_create(0);
        __block NSArray<NSURL *> *picked = nil;
        __block NSString *saveResult = nil;
        if (mode == RynthvxPickModeSave) {
            dispatch_async(dispatch_get_main_queue(), ^{
                RynthvxPresentSaveDialog(titleString, startDirectory, suggestedName, completion, &saveResult);
            });
            if (!RynthvxWait(completion, @"save")) {
                return NULL;
            }
            return RynthvxCopyUTF8(saveResult);
        }
        dispatch_async(dispatch_get_main_queue(), ^{
            RynthvxPresentPicker(mode, extensionList, completion, &picked);
        });
        NSString *label = [NSString stringWithFormat:@"pick(mode=%d)", mode];
        if (!RynthvxWait(completion, label)) {
            return NULL;
        }
        if (picked.count == 0) {
            return NULL;
        }
        RynthvxDialogLog(@"%@: importing %lu item(s)", label, (unsigned long)picked.count);
        NSMutableArray<NSString *> *paths = [NSMutableArray array];
        for (NSURL *url in picked) {
            NSError *error = nil;
            NSString *path = nil;
            NSString *documents = RynthvxDocumentsPath();
            if (mode == RynthvxPickModeFolder && documents &&
                ![url.path hasPrefix:[documents stringByAppendingString:@"/"]]) {
                path = RynthvxLinkPickedFolder(url, &error);
            } else {
                path = RynthvxImportPickedURL(url, &error);
            }
            if (path) {
                [paths addObject:path];
            } else {
                RynthvxDialogLog(@"%@: cannot import %@: %@", label, url.lastPathComponent, error);
            }
        }
        if (paths.count == 0) {
            return NULL;
        }
        return RynthvxCopyUTF8([paths componentsJoinedByString:@"\n"]);
    }
}

// Shows an alert with the given buttons (labels in display order) and returns
// the index of the button that was tapped, or -1 if the dialog was dismissed
// without a choice. Must be called from a worker thread.
int rynthvx_ios_message(const char *title,
                        const char *description,
                        const char *const *labels,
                        int label_count) {
    if (label_count <= 0 || !labels) {
        return -1;
    }
    if ([NSThread isMainThread]) {
        RynthvxDialogLog(@"message: rejected synchronous main-thread alert; use a worker thread");
        return -1;
    }
    @autoreleasepool {
        NSString *titleString = title ? [NSString stringWithUTF8String:title] : nil;
        NSString *descriptionString = description ? [NSString stringWithUTF8String:description] : nil;
        NSMutableArray<NSString *> *labelStrings = [NSMutableArray array];
        for (int index = 0; index < label_count; index++) {
            [labelStrings addObject:labels[index] ? [NSString stringWithUTF8String:labels[index]] : @""];
        }
        dispatch_semaphore_t completion = dispatch_semaphore_create(0);
        __block NSInteger chosen = -1;
        dispatch_async(dispatch_get_main_queue(), ^{
            RynthvxPresentMessage(titleString, descriptionString, labelStrings, completion, &chosen);
        });
        if (!RynthvxWait(completion, @"message")) {
            return -1;
        }
        return (int)chosen;
    }
}

// MARK: - Clipboard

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
