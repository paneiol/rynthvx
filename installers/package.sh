#!/bin/bash
set -euo pipefail
version=$(awk -F '"' '/^version =/{print $2;exit}' Cargo.toml)
mkdir -p dist
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
build="$PWD/target/release"
os=$(uname)
arch=$(uname -m)
if [[ ${CARGO_BUILD_TARGET:-} == aarch64-apple-darwin ]]; then
    build="$PWD/target/$CARGO_BUILD_TARGET/release"
    arch=arm64
elif [[ ${CARGO_BUILD_TARGET:-} == x86_64-apple-darwin ]]; then
    build="$PWD/target/$CARGO_BUILD_TARGET/release"
    arch=x86_64
fi
if [[ $os == Darwin ]]; then
    lipo "$build/rynthvx" -verify_arch "$arch"
    lipo "$build/std-resources/r1/libr1_llsm2.dylib" -verify_arch "$arch"
    app="$stage/standalone/Applications/RynthVX.app/Contents"
    plugins="$stage/vst3/Library/Audio/Plug-Ins/VST3"
    bin=MacOS
    ext=dylib
    plist() {
        cat > "$1/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>com.itspoofy.rynthvx.$2</string>
<key>CFBundleName</key><string>$3</string>
<key>CFBundleExecutable</key><string>$3</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundleVersion</key><string>$version</string>
<key>CFBundlePackageType</key><string>$4</string>
<key>NSHighResolutionCapable</key><true/>
<key>CFBundleIconFile</key><string>RynthVX.icns</string>
<key>NSMicrophoneUsageDescription</key><string>Record audio into a project.</string>
</dict></plist>
EOF
    }
    mkdir -p "$app/MacOS" "$app/Resources" "$stage/icon.iconset"
    for size in 16 32 128 256 512; do
        sips -z "$size" "$size" assets/branding/app-icon.png --out "$stage/icon.iconset/icon_${size}x$size.png"
        sips -z "$((size*2))" "$((size*2))" assets/branding/app-icon.png --out "$stage/icon.iconset/icon_${size}x$size@2x.png"
    done
    iconutil -c icns "$stage/icon.iconset" -o "$app/Resources/RynthVX.icns"
    plist "$app" editor RynthVX APPL
    cp "$build/rynthvx" "$app/MacOS/RynthVX"
    cp -R "$build/std-resources" "$app/Resources/"
    cp LICENSE "$app/Resources/"
    codesign --force -s - "$app/Resources/std-resources/r1/libr1_llsm2.dylib"
    codesign --force --deep -s - "$stage/standalone/Applications/RynthVX.app"
else
    plugins="$stage/vst3"
    cargo build --release --locked -p rynthvx_phone_helper --target x86_64-pc-windows-gnu
    helper="$PWD/target/x86_64-pc-windows-gnu/release/rynthvx-phone-helper.exe"
    bin=x86_64-linux
    ext=so
    mkdir -p "$stage/standalone"
    cp "$helper" "$stage/standalone/"
    cp -R "$build/rynthvx" "$build/std-resources" assets/branding/app-icon.png LICENSE "$stage/standalone/"
fi
for type in plugin ara; do
    name="RynthVX Plugin"
    if [[ $type == ara ]]; then name="RynthVX ARA"; fi
    bundle="$plugins/$name.vst3"
    mkdir -p "$bundle/Contents/$bin" "$bundle/Contents/Resources"
    cp LICENSE "$bundle/Contents/Resources/"
    if [[ $os == Linux ]]; then cp "$helper" "$bundle/Contents/Resources/"; fi
    cp -R "$build/std-resources" "$bundle/Contents/Resources/"
    lib="$build/librynthv_${type}_vst3.$ext"
    if [[ $os == Darwin ]]; then
        lipo "$lib" -verify_arch "$arch"
        cp "$lib" "$bundle/Contents/$bin/$name"
        plist "$bundle/Contents" "$type" "$name" BNDL
        cp "$app/Resources/RynthVX.icns" "$bundle/Contents/Resources/"
        codesign --force -s - "$bundle/Contents/Resources/std-resources/r1/libr1_llsm2.dylib"
        codesign --force --deep -s - "$bundle"
        nm -gU "$bundle/Contents/$bin/$name" | grep ' _GetPluginFactory$'
    else
        cp "$lib" "$bundle/Contents/$bin/$name.so"
        nm -D "$lib" | grep ' GetPluginFactory$'
        if ldd "$lib" | grep 'not found'; then exit 1; fi
    fi
done
if [[ $os == Darwin ]]; then
    for component in standalone vst3; do
        pkgbuild --root "$stage/$component" --identifier "com.itspoofy.rynthvx.$component" \
            --version "$version" --install-location / "$stage/$component.pkg"
    done
    productbuild --distribution installers/distribution.xml --package-path "$stage" "dist/RynthVX-macos-$arch.pkg"
    installer -showChoiceChangesXML -pkg "dist/RynthVX-macos-$arch.pkg" -target CurrentUserHomeDirectory
else
    out=dist/RynthVX-linux-x86_64.run
    cat installers/linux.sh > "$out"
    tar -czf - -C "$stage" standalone vst3 >> "$out"
    chmod +x "$out"
    HOME="$stage/home" bash "$out" --both
    HOME="$stage/home" bash "$out" --update
fi
