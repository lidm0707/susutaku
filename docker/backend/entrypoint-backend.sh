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

# Build the default sandbox image once (cached in the podman storage volume
# across restarts; skipped when it already exists).
ensure_sandbox_image() {
    podman image exists "$SANDBOX_IMAGE" && return 0
    podman build -f /usr/share/susutaku/sandbox/Containerfile \
        -t "$SANDBOX_IMAGE" /usr/share/susutaku/sandbox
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
