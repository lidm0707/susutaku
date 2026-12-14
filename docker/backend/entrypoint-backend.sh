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

# Build the default sandbox image (cached in the podman storage volume across
# restarts). The image carries a hash of its build files as a label: a
# backend image with new sandbox files (wallet CLI, browser wrapper, …)
# rebuilds it instead of keeping the stale one. The same label lets the
# backend drop per-agent caches committed from an older base
# (core-agent `podman/image.rs`, BUILD_LABEL).
SANDBOX_CTX=/usr/share/susutaku/sandbox
SANDBOX_LABEL=susutaku.sandbox.build
ensure_sandbox_image() {
    want=$(cd "$SANDBOX_CTX" && find . -type f | LC_ALL=C sort | xargs sha256sum | sha256sum | cut -c1-16)
    have=$(podman image inspect --format "{{ index .Labels \"$SANDBOX_LABEL\" }}" "$SANDBOX_IMAGE" 2>/dev/null || true)
    [ "$have" = "$want" ] && return 0
    echo "building sandbox image ($SANDBOX_LABEL=$want, was '${have:-none}')"
    podman build -f "$SANDBOX_CTX/Containerfile" --label "$SANDBOX_LABEL=$want" \
        -t "$SANDBOX_IMAGE" "$SANDBOX_CTX"
}

if command -v podman >/dev/null 2>&1; then
    STORAGE="${SUSUTAKU_PODMAN_STORAGE:-overlay}"
    write_storage_conf "$STORAGE"
    # Overlay must actually run a container here; otherwise fall back to vfs.
    if [ "$STORAGE" = overlay ] && ! { ensure_sandbox_image \
        && podman run --rm --network=none "$SANDBOX_IMAGE" true; }; then
        echo "podman overlay storage unusable here; falling back to vfs"
        write_storage_conf vfs
    fi
    ensure_sandbox_image \
        || echo "sandbox image build failed; sandbox runs will error until it exists"
fi

exec /usr/local/bin/backend
