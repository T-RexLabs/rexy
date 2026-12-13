FROM debian:bookworm-slim AS package

ARG REXY_GUEST_PROFILE=standard
RUN extras=''; \
    if [ "$REXY_GUEST_PROFILE" = development ]; then \
        extras='ca-certificates clang-14 curl e2fsprogs git make pkg-config xz-utils'; \
    fi; \
    apt-get update && apt-get install -y --no-install-recommends $extras \
        bash busybox-static cpio gcc libc6-dev kmod python3 util-linux zstd "linux-image-$(dpkg --print-architecture)" \
    && rm -rf /var/lib/apt/lists/*

COPY guest-init /guest-init
COPY provision-rust /provision-rust
COPY provision-go /provision-go
SHELL ["/bin/bash", "-o", "pipefail", "-c"]
RUN --mount=type=bind,from=project,target=/source \
    --mount=type=tmpfs,target=/rootfs \
    set -eu; \
    set -- /boot/vmlinuz-*; \
    kernel="$1"; \
    version="${kernel#/boot/vmlinuz-}"; \
    mkdir -p /image /rootfs/dev /rootfs/proc /rootfs/sys /rootfs/tmp /rootfs/etc; \
    case "$(dpkg --print-architecture)" in \
        arm64) if gzip -t "$kernel" 2>/dev/null; then gzip -dc "$kernel" > /image/kernel; else cp "$kernel" /image/kernel; fi ;; \
        amd64) cp "$kernel" /image/kernel ;; \
        *) exit 1 ;; \
    esac; \
    mkdir -p /rootfs/usr; \
    cp -a /usr/bin /usr/sbin /usr/include /rootfs/usr/; \
    tar -C /usr -cf - --exclude=lib/modules lib | tar -C /rootfs/usr -xf -; \
    rm -rf /rootfs/lib; \
    cp -a /lib /bin /sbin /rootfs/; \
    if [ -e /lib64 ]; then cp -a /lib64 /rootfs/; fi; \
    cp -a /etc/alternatives /rootfs/etc/; \
    mkdir -p "/rootfs/lib/modules/$version"; \
    modules='virtio_pci virtio_console'; \
    if [ "$REXY_GUEST_PROFILE" = development ]; then \
        modules="$modules virtio_blk ext4 overlay"; \
        mkdir -p /rootfs/usr/share; \
        cp -a /usr/share/git-core /rootfs/usr/share/; \
        bash /provision-rust; \
        bash /provision-go; \
        touch /rootfs/etc/rexy-development; \
    fi; \
    for module in $modules; do \
        modprobe -S "$version" --show-depends "$module"; \
    done > /module-list; \
    while read -r operation path rest; do \
        if [ "$operation" = insmod ]; then \
            mkdir -p "/rootfs$(dirname "$path")"; \
            cp "$path" "/rootfs$path"; \
        fi; \
    done </module-list; \
    depmod -b /rootfs "$version" 2>/dev/null; \
    cp /guest-init /rootfs/init; \
    chmod 0755 /rootfs/init; \
    cd /rootfs; \
    compressor=(gzip -n); \
    if grep -qx CONFIG_RD_ZSTD=y "/boot/config-$version"; then \
        compressor=(zstd -q -15 -T2 -c); \
    elif [ "$REXY_GUEST_PROFILE" = development ]; then \
        echo 'The development kernel must support Zstd.' >&2; exit 1; \
    fi; \
    find . -print0 | cpio --null -o --format=newc --quiet | "${compressor[@]}" > /image/initramfs

FROM scratch
COPY --from=package /image/ /
