#!/bin/sh
# Relay the OAuth loopback callback into container loopback.
#
# `codex login` binds its callback server to 127.0.0.1:1455 inside the
# container, but Docker's published port arrives on the container's eth0
# interface — so the browser's redirect would die with an empty response.
# socat bridges eth0:1455 -> 127.0.0.1:1455 (no conflict: loopback and the
# interface IP are distinct bind addresses).
set -e

CONTAINER_IP=$(hostname -i | awk '{print $1}')
if [ -n "$CONTAINER_IP" ]; then
    socat "TCP4-LISTEN:1455,bind=${CONTAINER_IP},fork,reuseaddr" \
        "TCP4:127.0.0.1:1455" &
fi

SANDBOX_IMAGE=localhost/susutaku-sandbox:latest

# Podman storage driver for the nested sandbox. `overlay` (fuse-overlayfs)
# creates a container in ~0.2 s; `vfs` copies the whole image per container
# (3-5 s) but needs neither kernel overlay mounts nor /dev/fuse. Each driver
# keeps its own graphroot (overlay one nested inside the persisted storage
# volume): podman refuses to reopen a store with another
# driver, and switching back keeps the old images.
write_storage_conf() {
    case "$1" in
        overlay)
            printf '[storage]\ndriver = "overlay"\nrunroot = "/run/containers/storage-overlay"\ngraphroot = "/var/lib/containers/storage/overlay-root"\n\n[storage.options.overlay]\nmount_program = "/usr/bin/fuse-overlayfs"\n'
            ;;
        *)
            printf '[storage]\ndriver = "vfs"\nrunroot = "/run/containers/storage"\ngraphroot = "/var/lib/containers/storage"\n'
            ;;
    esac > /etc/containers/storage.conf
}

# The default sandbox image lives in the podman storage volume across
# restarts. It carries a hash of its build files as a label: a backend image
# with new sandbox files (wallet CLI, browser wrapper, …) rebuilds it instead
# of keeping the stale one. The same label lets the backend skip per-agent
# caches committed from an older base (core-agent `podman/image.rs`).
#
# Only a missing image is built before the backend starts (sandboxes cannot
# run without one). An outdated image is rebuilt in the background: the
# backend answers at once (no 502 behind nginx while it builds) and sandboxes
# keep the old image until the new one is tagged.
SANDBOX_CTX=/usr/share/susutaku/sandbox
SANDBOX_LABEL=susutaku.sandbox.build
sandbox_build_id() {
    (cd "$SANDBOX_CTX" && find . -type f | LC_ALL=C sort | xargs sha256sum | sha256sum | cut -c1-16)
}
sandbox_image_current() {
    have=$(podman image inspect --format "{{ index .Labels \"$SANDBOX_LABEL\" }}" "$SANDBOX_IMAGE" 2>/dev/null || true)
    [ "$have" = "$(sandbox_build_id)" ]
}
build_sandbox_image() {
    want=$(sandbox_build_id)
    echo "building sandbox image ($SANDBOX_LABEL=$want)"
    podman build -f "$SANDBOX_CTX/Containerfile" --label "$SANDBOX_LABEL=$want" \
        -t "$SANDBOX_IMAGE" "$SANDBOX_CTX"
}
ensure_sandbox_image() {
    podman image exists "$SANDBOX_IMAGE" || build_sandbox_image
}

# Podman's runtime state belongs to one boot, but `/run` is part of the
# container's disk here: after a Docker/host reboot the same container starts
# again with the old state and podman refuses every command ("current system
# boot ID differs from cached boot ID"). No podman runs yet at this point, so
# the state is always stale. Images and caches are in /var/lib/containers.
clear_podman_runtime_state() {
    rm -rf /run/libpod /run/crun /run/containers/storage /run/containers/storage-overlay
}

if command -v podman >/dev/null 2>&1; then
    clear_podman_runtime_state
    STORAGE="${SUSUTAKU_PODMAN_STORAGE:-overlay}"
    write_storage_conf "$STORAGE"
    # Overlay must actually run a container here; otherwise fall back to vfs.
    if [ "$STORAGE" = overlay ] && ! { ensure_sandbox_image \
        && podman run --rm --network=none "$SANDBOX_IMAGE" true; }; then
        echo "podman overlay storage unusable here; falling back to vfs"
        write_storage_conf vfs
    fi
    if ! podman image exists "$SANDBOX_IMAGE"; then
        build_sandbox_image \
            || echo "sandbox image build failed; sandbox runs will error until it exists"
    elif ! sandbox_image_current; then
        echo "sandbox image is outdated; rebuilding in the background"
        { build_sandbox_image && echo "sandbox image rebuilt" \
            || echo "sandbox image rebuild failed; the old image stays in use"; } &
    fi
fi

exec /usr/local/bin/backend
