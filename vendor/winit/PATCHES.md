# Vendored winit 0.30.13 (patched for the UIScene lifecycle)

This directory is the published `winit` 0.30.13 crate from crates.io, patched
for RynthVX so the iOS app can launch on iOS 27.

## Why

Apps built with the iOS 27 SDK must adopt UIKit's scene-based life cycle
(`UIApplicationSceneManifest` in `Info.plist`); otherwise UIKit kills them at
launch with `EXC_BREAKPOINT` in
`UIApplicationEvaluateRuntimeIssueForNoSceneLifecycleAdoption`. Once a manifest
is present, UIKit creates a window scene automatically, but a `UIWindow` is
only shown after it is attached to that scene, which winit 0.30.13 does not do.

## Patch

The minimal backport from the second commit of
<https://github.com/rust-windowing/winit/pull/4723> (branch
`uiscene-minimal-v0.30`, author molenick), commit
`94d6a23c425023810a0879aa7a03abb2e4f1decc`:

- `Cargo.toml`: enable the `UIScene` and `UIWindowScene` features of
  `objc2-ui-kit`.
- `src/platform_impl/ios/app_state.rs`: add a `scenes` (iOS 13+) entry to
  `os_capabilities!`.
- `src/platform_impl/ios/window.rs`: when creating a `WinitUIWindow`, attach
  it to the first connected `UIWindowScene` if it has no scene yet.

It is paired with `UIApplicationSceneManifest` in `ios/RynthVX/Info.plist`.
The alternative upstream PR #4888 is a larger rework of the iOS backend for
the unreleased winit 0.31 and is not needed here.

## Nested run-loop pump for native dialogs

`ios/RynthVX/Bridge.m` presents UIKit pickers/alerts synchronously and pumps
`NSDefaultRunLoopMode` while winit is inside a user callback (`drawRect:` /
`RedrawRequested` / `InUserCallback`). The stock run-loop observers would then
call `handle_main_events_cleared` / `handle_wakeup_transition` /
`handle_events_cleared` re-entrantly and abort with
`ProcessingRedraws happened unexpectedly`.

- `src/platform_impl/ios/app_state.rs`: add an atomic
  `NESTED_RUN_LOOP_PUMPING` flag exported as
  `rynthvx_winit_ios_set_nested_run_loop_pump(bool)`.
- `src/platform_impl/ios/event_loop.rs`: all three control-flow run-loop
  observers return early while that flag is set.
- `src/platform_impl/ios/app_state.rs`: `handle_wakeup_transition`,
  `handle_main_events_cleared`, `handle_events_cleared` and `terminated` also
  return early while the flag is set. The last one matters because iOS can
  terminate the app while a dialog is open (user swipes it away); without the
  guard `terminated_transition` panics with "`LoopExiting` happened while not
  processing events InUserCallback" and aborts instead of exiting.
- `src/platform_impl/ios/view.rs`: `drawRect:` does not queue another
  `RedrawRequested` while a native dialog owns the nested run loop.

`Bridge.m` additionally defers `presentViewController:` to the next main
run-loop turn (presenting synchronously from inside `drawRect:` can leave the
transition unfinished, so the delegate never fires and the synchronous wait
hangs), stops waiting with a 15 s watchdog if UIKit never presents the dialog,
and logs every step to `Documents/rynthvx-dialogs.log`.

## Updating

Delete this directory and the `[patch.crates-io]` entry in the root
`Cargo.toml` once a winit 0.30.x release (used by eframe 0.36) includes the
fix.
