// Native iPadOS main menu bridge.
//
// Rust serializes the same menu tree shown by egui into JSON. On iOS 26 and
// later, UIMainMenuSystem replaces the system menus with that tree. Commands
// are keyless UICommands: egui remains responsible for keyboard shortcuts so
// UIKit cannot swallow text-editing shortcuts. Selecting a command enqueues
// its stable string id and wakes egui; Rust polls the queue on the next frame.
//
// The first JSON menu supplies the children of UIMenuApplication. Remaining
// entries are top-level menus inserted after it. Runs between separators and
// section headers become display-inline UIMenus, UIKit's separator equivalent.

#import "BridgeInternal.h"
#import <dispatch/dispatch.h>
#import <objc/runtime.h>
#import <stdbool.h>

// Exported by src/ui/chrome/ios_menu.rs. It is safe to call before egui has
// registered its Context; in that case the wake-up is simply ignored.
extern void rynthvx_ios_menu_wake(void);

static NSString *RynthvxMenuJSON;
static NSMutableArray<NSString *> *RynthvxMenuCommands;
static id RynthvxMenuLaunchObserver;
static BOOL RynthvxMenuInstalled;
static BOOL RynthvxMenuReady;

@interface UIApplication (RynthvxMainMenuAction)
- (void)rynthvxPerformMenuCommand:(UICommand *)command;
@end

static NSString *RynthvxMenuString(id value) {
    return [value isKindOfClass:[NSString class]] ? value : nil;
}

static BOOL RynthvxMenuBool(NSDictionary *node, NSString *key, BOOL fallback) {
    id value = node[key];
    return [value isKindOfClass:[NSNumber class]] ? [value boolValue] : fallback;
}

static void RynthvxEnqueueMenuCommand(NSString *identifier) {
    if (identifier.length == 0) {
        return;
    }
    @synchronized (RynthvxMenuCommands) {
        [RynthvxMenuCommands addObject:identifier];
    }
    RynthvxDialogLog(@"menu: queued command %@", identifier);
    rynthvx_ios_menu_wake();
}

// IMP installed on UIApplication. Nil-targeted UICommands travel up the
// responder chain, which always ends at the application regardless of which
// winit view is first responder.
static void RynthvxPerformMenuCommand(id self, SEL selector, UICommand *command) {
    (void)self;
    (void)selector;
    if (![command isKindOfClass:[UICommand class]]) {
        return;
    }
    NSString *identifier = RynthvxMenuString(command.propertyList);
    RynthvxEnqueueMenuCommand(identifier);
}

static void RynthvxInstallCommandHandler(void) {
    SEL selector = @selector(rynthvxPerformMenuCommand:);
    BOOL added = class_addMethod([UIApplication class], selector,
                                 (IMP)RynthvxPerformMenuCommand, "v@:@");
    RynthvxDialogLog(@"menu: UIApplication command handler %@", added ? @"installed" : @"already present");
}

static UICommand *RynthvxBuildCommand(NSDictionary *node, BOOL inheritedEnabled) {
    NSString *identifier = RynthvxMenuString(node[@"id"]);
    if (identifier.length == 0) {
        return nil;
    }
    NSString *title = RynthvxMenuString(node[@"title"]) ?: @"";
    BOOL enabled = inheritedEnabled && RynthvxMenuBool(node, @"enabled", YES);
    UICommand *command = [UICommand commandWithTitle:title
                                               image:nil
                                              action:@selector(rynthvxPerformMenuCommand:)
                                        propertyList:identifier];
    command.attributes = enabled ? 0 : UIMenuElementAttributesDisabled;
    command.state = RynthvxMenuBool(node, @"checked", NO)
        ? UIMenuElementStateOn : UIMenuElementStateOff;
    return command;
}

static NSArray<UIMenuElement *> *RynthvxBuildElements(NSArray *nodes, BOOL inheritedEnabled);

static UIMenuElement *RynthvxBuildElement(NSDictionary *node, BOOL inheritedEnabled) {
    NSString *kind = RynthvxMenuString(node[@"kind"]);
    if ([kind isEqualToString:@"action"]) {
        return RynthvxBuildCommand(node, inheritedEnabled);
    }
    if (![kind isEqualToString:@"submenu"]) {
        return nil;
    }
    BOOL enabled = inheritedEnabled && RynthvxMenuBool(node, @"enabled", YES);
    id rawChildren = node[@"children"];
    NSArray *children = [rawChildren isKindOfClass:[NSArray class]] ? rawChildren : @[];
    NSArray<UIMenuElement *> *elements = RynthvxBuildElements(children, enabled);
    if (elements.count == 0) {
        return nil;
    }
    NSString *title = RynthvxMenuString(node[@"title"]) ?: @"";
    return [UIMenu menuWithTitle:title image:nil identifier:nil options:0 children:elements];
}

// Converts action/submenu nodes plus separator/header markers into UIKit
// elements. Empty sections are dropped. A single untitled section needs no
// wrapper; multiple sections use UIMenuOptionsDisplayInline.
static NSArray<UIMenuElement *> *RynthvxBuildElements(NSArray *nodes, BOOL inheritedEnabled) {
    NSMutableArray<id> *sectionTitles = [NSMutableArray arrayWithObject:[NSNull null]];
    NSMutableArray<NSMutableArray<UIMenuElement *> *> *sectionChildren =
        [NSMutableArray arrayWithObject:[NSMutableArray array]];

    for (id rawNode in nodes) {
        if (![rawNode isKindOfClass:[NSDictionary class]]) {
            continue;
        }
        NSDictionary *node = rawNode;
        NSString *kind = RynthvxMenuString(node[@"kind"]);
        if ([kind isEqualToString:@"separator"] || [kind isEqualToString:@"header"]) {
            id title = [NSNull null];
            if ([kind isEqualToString:@"header"]) {
                title = RynthvxMenuString(node[@"title"]) ?: @"";
            }
            [sectionTitles addObject:title];
            [sectionChildren addObject:[NSMutableArray array]];
            continue;
        }
        UIMenuElement *element = RynthvxBuildElement(node, inheritedEnabled);
        if (element) {
            [sectionChildren.lastObject addObject:element];
        }
    }

    if (sectionChildren.count == 1 && sectionTitles.firstObject == [NSNull null]) {
        return sectionChildren.firstObject;
    }

    NSMutableArray<UIMenuElement *> *result = [NSMutableArray array];
    for (NSUInteger index = 0; index < sectionChildren.count; index++) {
        NSArray<UIMenuElement *> *children = sectionChildren[index];
        if (children.count == 0) {
            continue;
        }
        id rawTitle = sectionTitles[index];
        if (rawTitle == [NSNull null] && children.count == 1) {
            UIMenuElement *only = children.firstObject;
            if ([only isKindOfClass:[UIMenu class]] &&
                (((UIMenu *)only).options & UIMenuOptionsDisplayInline) != 0) {
                [result addObject:only];
                continue;
            }
        }
        NSString *title = rawTitle == [NSNull null] ? @"" : rawTitle;
        [result addObject:[UIMenu menuWithTitle:title
                                          image:nil
                                     identifier:nil
                                        options:UIMenuOptionsDisplayInline
                                       children:children]];
    }
    return result;
}

static BOOL RynthvxBuildMainMenu(id<UIMenuBuilder> builder) {
    if (RynthvxMenuJSON.length == 0) {
        RynthvxDialogLog(@"menu: build skipped, no Rust snapshot yet");
        return NO;
    }
    NSData *data = [RynthvxMenuJSON dataUsingEncoding:NSUTF8StringEncoding];
    NSError *error = nil;
    id parsed = [NSJSONSerialization JSONObjectWithData:data options:0 error:&error];
    if (![parsed isKindOfClass:[NSDictionary class]]) {
        RynthvxDialogLog(@"menu: invalid snapshot JSON: %@", error);
        return NO;
    }
    id rawMenus = parsed[@"menus"];
    if (![rawMenus isKindOfClass:[NSArray class]] || [rawMenus count] == 0) {
        RynthvxDialogLog(@"menu: snapshot has no menus");
        return NO;
    }
    NSArray *menus = rawMenus;
    UIMenu *root = [builder menuForIdentifier:UIMenuRoot];
    if (!root) {
        RynthvxDialogLog(@"menu: builder has no UIMenuRoot");
        return NO;
    }

    // Build every new element before mutating the builder. All elements are
    // freshly created, so no UICommand can still be owned by a system menu.
    NSArray<UIMenuElement *> *applicationChildren = nil;
    NSString *applicationTitle = @"RynthVX";
    if ([menus.firstObject isKindOfClass:[NSDictionary class]]) {
        NSDictionary *application = menus.firstObject;
        BOOL enabled = RynthvxMenuBool(application, @"enabled", YES);
        id rawChildren = application[@"children"];
        NSArray *children = [rawChildren isKindOfClass:[NSArray class]] ? rawChildren : @[];
        applicationChildren = RynthvxBuildElements(children, enabled);
        applicationTitle = RynthvxMenuString(application[@"title"]) ?: applicationTitle;
    }

    NSMutableArray<UIMenu *> *topLevelMenus = [NSMutableArray array];
    for (NSUInteger index = 1; index < menus.count; index++) {
        if (![menus[index] isKindOfClass:[NSDictionary class]]) {
            continue;
        }
        NSDictionary *node = menus[index];
        BOOL enabled = RynthvxMenuBool(node, @"enabled", YES);
        id rawChildren = node[@"children"];
        NSArray *children = [rawChildren isKindOfClass:[NSArray class]] ? rawChildren : @[];
        NSArray<UIMenuElement *> *elements = RynthvxBuildElements(children, enabled);
        if (elements.count == 0) {
            continue;
        }
        NSString *title = RynthvxMenuString(node[@"title"]) ?: @"";
        NSString *identifier = RynthvxMenuString(node[@"id"]);
        identifier = identifier.length > 0
            ? [NSString stringWithFormat:@"rynthvx.menu.%@", identifier]
            : [NSString stringWithFormat:@"rynthvx.menu.%lu", (unsigned long)index];
        [topLevelMenus addObject:[UIMenu menuWithTitle:title
                                                 image:nil
                                            identifier:identifier
                                               options:0
                                              children:elements]];
    }

    @try {
        // Remove UIKit's File/Edit/View/Window/Help defaults. The application
        // menu is retained and receives our About/Settings children below.
        for (UIMenuElement *child in [root.children copy]) {
            if (![child isKindOfClass:[UIMenu class]]) {
                continue;
            }
            UIMenu *menu = (UIMenu *)child;
            if (![menu.identifier isEqualToString:UIMenuApplication]) {
                [builder removeMenuForIdentifier:menu.identifier];
            }
        }

        UIMenuIdentifier anchor = nil;
        if (applicationChildren) {
            UIMenu *application = [builder menuForIdentifier:UIMenuApplication];
            if (application) {
                [builder replaceMenuForIdentifier:UIMenuApplication
                                         withMenu:[application menuByReplacingChildren:applicationChildren]];
                anchor = UIMenuApplication;
            } else {
                UIMenu *application = [UIMenu menuWithTitle:applicationTitle
                                                      image:nil
                                                 identifier:@"rynthvx.menu.application"
                                                    options:0
                                                   children:applicationChildren];
                [builder insertChildMenu:application atStartOfMenuForIdentifier:UIMenuRoot];
                anchor = application.identifier;
            }
        }

        for (UIMenu *menu in topLevelMenus) {
            if (anchor) {
                [builder insertSiblingMenu:menu afterMenuForIdentifier:anchor];
            } else {
                [builder insertChildMenu:menu atStartOfMenuForIdentifier:UIMenuRoot];
            }
            anchor = menu.identifier;
        }
    } @catch (NSException *exception) {
        RynthvxDialogLog(@"menu: UIKit build failed: %@", exception);
        return NO;
    }

    return YES;
}

static void RynthvxMainMenuBuildHandler(id<UIMenuBuilder> builder) {
    BOOL built = RynthvxBuildMainMenu(builder);
    if (built && !RynthvxMenuReady) {
        RynthvxMenuReady = YES;
        RynthvxDialogLog(@"menu: native menu is active; egui menu bar will be hidden");
        rynthvx_ios_menu_wake();
    }
}

static void RynthvxInstallMainMenu(void) API_AVAILABLE(ios(26.0));
static void RynthvxInstallMainMenu(void) {
    if (RynthvxMenuInstalled) {
        return;
    }
    UIMainMenuSystemConfiguration *configuration = [UIMainMenuSystemConfiguration new];
    configuration.newScenePreference = UIMenuSystemElementGroupPreferenceRemoved;
    configuration.documentPreference = UIMenuSystemElementGroupPreferenceRemoved;
    configuration.printingPreference = UIMenuSystemElementGroupPreferenceRemoved;
    configuration.findingPreference = UIMenuSystemElementGroupPreferenceRemoved;
    configuration.toolbarPreference = UIMenuSystemElementGroupPreferenceRemoved;
    configuration.sidebarPreference = UIMenuSystemElementGroupPreferenceRemoved;
    configuration.inspectorPreference = UIMenuSystemElementGroupPreferenceRemoved;
    configuration.textFormattingPreference = UIMenuSystemElementGroupPreferenceRemoved;
    [[UIMainMenuSystem sharedSystem] setBuildConfiguration:configuration
                                              buildHandler:^(id<UIMenuBuilder> builder) {
        RynthvxMainMenuBuildHandler(builder);
    }];
    RynthvxMenuInstalled = YES;
    RynthvxDialogLog(@"menu: UIMainMenuSystem build handler installed");
}

// Called from main.m before winit enters UIApplicationMain. The notification
// arrives at the same launch stage as application:didFinishLaunching:, the
// point recommended by Apple for installing the main-menu build handler.
void rynthvx_ios_menu_boot(void) {
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        RynthvxMenuCommands = [NSMutableArray new];
        RynthvxInstallCommandHandler();
        if (@available(iOS 26.0, *)) {
            RynthvxMenuLaunchObserver = [[NSNotificationCenter defaultCenter]
                addObserverForName:UIApplicationDidFinishLaunchingNotification
                            object:nil
                             queue:[NSOperationQueue mainQueue]
                        usingBlock:^(NSNotification *notification) {
                (void)notification;
                RynthvxInstallMainMenu();
            }];
            RynthvxDialogLog(@"menu: launch observer installed");
        } else {
            RynthvxDialogLog(@"menu: iOS < 26, keeping the egui menu fallback");
        }
    });
}

void rynthvx_ios_menu_set_json(const char *utf8) {
    if (!utf8) {
        return;
    }
    NSString *json = [NSString stringWithUTF8String:utf8];
    if (!json) {
        RynthvxDialogLog(@"menu: Rust snapshot was not valid UTF-8");
        return;
    }
    if ([RynthvxMenuJSON isEqualToString:json]) {
        return;
    }
    RynthvxMenuJSON = [json copy];
    if (RynthvxMenuInstalled) {
        if (@available(iOS 26.0, *)) {
            [[UIMainMenuSystem sharedSystem] setNeedsRebuild];
        }
    }
}

bool rynthvx_ios_menu_active(void) {
    return RynthvxMenuInstalled && RynthvxMenuReady;
}

char *rynthvx_ios_menu_take_command(void) {
    NSString *identifier = nil;
    @synchronized (RynthvxMenuCommands) {
        if (RynthvxMenuCommands.count > 0) {
            identifier = RynthvxMenuCommands.firstObject;
            [RynthvxMenuCommands removeObjectAtIndex:0];
        }
    }
    return RynthvxCopyUTF8(identifier);
}

// top, left, bottom, right in UIKit points. Rust calls this from the UI thread
// every frame, so revealing the iPadOS menu bar cannot leave stale insets.
void rynthvx_ios_safe_area_insets(double *insets) {
    if (!insets) {
        return;
    }
    UIEdgeInsets value = UIEdgeInsetsZero;
    if ([NSThread isMainThread]) {
        UIWindow *window = RynthvxAppWindow();
        if (window) {
            value = window.safeAreaInsets;
        }
    }
    insets[0] = value.top;
    insets[1] = value.left;
    insets[2] = value.bottom;
    insets[3] = value.right;
}
