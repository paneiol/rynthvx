#!/bin/bash
set -euo pipefail
app="$HOME/.local/lib/rynthvx"
plugins="$HOME/.vst3"
mode=${1:-}
if [[ -z $mode ]]; then
    if command -v zenity >/dev/null && [[ -n ${DISPLAY:-}${WAYLAND_DISPLAY:-} ]]; then
        choice=$(zenity --list --checklist --title="Install RynthVX" --text="Select components for this user" --column=Install --column=Component TRUE Standalone TRUE VST3) || exit 0
        case "$choice" in
            Standalone) mode=--standalone ;;
            VST3) mode=--vst3 ;;
            *'|'*) mode=--both ;;
            *) exit 0 ;;
        esac
    else
        read -rp 'Install RynthVX [1] Standalone [2] VST3 [3] Both: ' choice
        case "$choice" in
            1) mode=--standalone ;;
            2) mode=--vst3 ;;
            3) mode=--both ;;
            *) exit 1 ;;
        esac
    fi
fi
if [[ $mode == --update ]]; then
    mode=--standalone
    if [[ -d "$plugins/RynthVX Plugin.vst3" || -d "$plugins/RynthVX ARA.vst3" ]]; then mode=--both; fi
fi
case "$mode" in
    --standalone|--vst3|--both) ;;
    *) echo "Usage: bash $0 [--standalone|--vst3|--both]" >&2; exit 1 ;;
esac
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
start=$(awk '/^__ARCHIVE__$/{print NR+1;exit}' "$0")
tail -n +"$start" "$0" | tar -xzf - -C "$stage"
if [[ $mode != --vst3 ]]; then
    mkdir -p "$app" "$HOME/.local/bin" "$HOME/.local/share/applications"
    cp -R --remove-destination "$stage/standalone/." "$app/"
    ln -sfn "$app/rynthvx" "$HOME/.local/bin/rynthvx"
    cat > "$HOME/.local/share/applications/rynthvx.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=RynthVX
Exec="$app/rynthvx" %f
Icon=$app/app-icon.png
Categories=AudioVideo;Audio;Music;
Terminal=false
EOF
fi
if [[ $mode != --standalone ]]; then
    mkdir -p "$plugins"
    cp -R --remove-destination "$stage/vst3/." "$plugins/"
fi
echo "RynthVX installed."
exit 0
__ARCHIVE__
