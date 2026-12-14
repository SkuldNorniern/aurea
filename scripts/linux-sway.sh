#!/usr/bin/env bash
# Runs the Linux window size tests under headless sway, on Wayland and on XWayland.
# usage: scripts/linux-sway.sh [scale] [filter]      cargo features: FEATURES=a,b
set -u

scale=${1:-1}
filter=${2:-window::size}

# Xwayland needs a writable /tmp/.X11-unix; WSLg mounts it read-only
if [ -z "${AUREA_SWAY_NS:-}" ] && ! { mkdir -p /tmp/.X11-unix && : >/tmp/.X11-unix/.probe; } 2>/dev/null; then
    export AUREA_SWAY_NS=1
    exec unshare -m --propagation private bash -c 'mount -t tmpfs tmpfs /tmp/.X11-unix && exec "$0" "$@"' "$0" "$@"
fi
rm -f /tmp/.X11-unix/.probe 2>/dev/null

root=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
chmod 700 "$work"
export XDG_RUNTIME_DIR=$work
export WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman

# every window floats; the tiling tests turn that off for their own windows
cat >"$work/config" <<EOF
default_border none
output HEADLESS-1 mode $((1280 * scale))x$((800 * scale)) scale $scale
xwayland enable
for_window [all] floating enable
exec sh -c 'echo "\$SWAYSOCK \$WAYLAND_DISPLAY \$DISPLAY" > $work/env'
EOF

sway -c "$work/config" >"$work/sway.log" 2>&1 &
sway_pid=$!
trap 'kill $sway_pid 2>/dev/null; wait $sway_pid 2>/dev/null; rm -rf "$work"' EXIT

for _ in $(seq 100); do
    [ -s "$work/env" ] && break
    kill -0 $sway_pid 2>/dev/null || break
    sleep 0.1
done
if [ ! -s "$work/env" ]; then
    echo "sway did not start" >&2
    cat "$work/sway.log" >&2
    exit 1
fi
read -r SWAYSOCK WAYLAND_DISPLAY X_DISPLAY <"$work/env"
export SWAYSOCK WAYLAND_DISPLAY AUREA_SWAY=1

features=()
[ -n "${FEATURES:-}" ] && features=(--features "$FEATURES")
cd "$root" || exit 1
cargo test --lib "${features[@]}" --no-run || exit 1

status=0
echo "== wayland, scale $scale =="
env -u DISPLAY GDK_BACKEND=wayland \
    cargo test --lib "${features[@]}" -- --ignored --test-threads=1 "$filter" || status=1
echo "== xwayland, scale $scale =="
env DISPLAY="$X_DISPLAY" GDK_BACKEND=x11 \
    cargo test --lib "${features[@]}" -- --ignored --test-threads=1 "$filter" || status=1
exit $status
