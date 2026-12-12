#!/usr/bin/env bash
# Builds the guest image for the VM runner (ADR 0007) into guest/out/, for the host's architecture (aarch64
# or x86_64): the kernel `Image`,
# `initrd.cpio.gz`, holding the agent as /init and the virtualization probes (corpus/probe), and
# `upper.ext4`, the empty disk that keeps the changes to a service's files (ADR 0030).
# Run it through devbox: `devbox run build-guest`.
set -euo pipefail

guest="$(cd "$(dirname "$0")" && pwd)"
repo="$(dirname "$guest")"
cache="$guest/.cache"
out="$guest/out"
staging="$out/staging"
mkdir -p "$cache" "$out"

# Each architecture's names: Kata's, nix's, Rust's, zig's and Go's, the glibc loader, and the kernel.
# flake.nix repeats the Kata version and the kernel's name and hashes (ADR 0080): change them together.
case "$(uname -m)" in
  arm64 | aarch64)
    arch=aarch64 kata_arch=arm64 goarch=arm64 loader=ld-linux-aarch64.so.1
    kernel_name=vmlinux-6.18.56-208
    kernel_sha256=dece388830720fe8bddb41552fff5f486240aeece5acc0aebc1812761e3e3f66
    ;;
  x86_64)
    arch=x86_64 kata_arch=amd64 goarch=amd64 loader=ld-linux-x86-64.so.2
    kernel_name=vmlinux-6.18.56-208
    kernel_sha256=f87d8359035cb7557b16a319e6431ea09b183e62268aef436bf8dc6530d786b6
    ;;
  *)
    echo "no guest for $(uname -m)" >&2
    exit 1
    ;;
esac

# The kernel: Kata Containers' guest kernel, which builds in virtio, vsock and overlayfs.
kata_version=4.3.1
kernel="$cache/$kernel_name"
if [ ! -f "$kernel" ]; then
  echo "fetching $kernel_name from the Kata $kata_version release (streams 0.7 to 1 GB)"
  curl -fsSL "https://github.com/kata-containers/kata-containers/releases/download/$kata_version/kata-static-$kata_version-$kata_arch.tar.zst" \
    | zstd -dc \
    | tar -xOf - "./opt/kata/share/kata-containers/$kernel_name" > "$kernel.tmp"
  mv "$kernel.tmp" "$kernel"
fi
echo "$kernel_sha256  $kernel" | shasum -a 256 -c --quiet
cp "$kernel" "$out/Image"

# The glibc runtime for the dynamic probe, substituted from the nix binary cache (no Linux builder).
nixpkgs=github:NixOS/nixpkgs/55ba7f49ef2962b42cbd126522b7df5f95037679
glibc="$(nix build --max-jobs 0 --no-link --print-out-paths "$nixpkgs#legacyPackages.$arch-linux.glibc.out")"

rm -rf "$staging"
mkdir -p "$staging"/{bin,lib,proc,sys,dev,run,tmp,work,work-base}
cp "$glibc/lib/$loader" "$glibc/lib/libc.so.6" "$staging/lib/"
chmod 755 "$staging"/lib/*
# x86_64 programs look for their loader in /lib64.
if [ "$arch" = x86_64 ]; then ln -s lib "$staging/lib64"; fi

# The agent, as /init.
(cd "$guest" && cargo build --release --quiet --target "$arch-unknown-linux-musl")
cp "$guest/target/$arch-unknown-linux-musl/release/pbt-agent" "$staging/init"

# The probes: static musl and dynamic glibc from the same C source, and a static Go build.
export ZIG_LOCAL_CACHE_DIR="$cache/zig" ZIG_GLOBAL_CACHE_DIR="$cache/zig"
zig cc -target "$arch-linux-musl" -static -O2 -o "$staging/bin/probe-musl" "$repo/corpus/probe/probe.c"
zig cc -target "$arch-linux-gnu.2.38" -O2 -Wl,-rpath,/lib -o "$staging/bin/probe-glibc" "$repo/corpus/probe/probe.c"
(cd "$repo/corpus/probe" && CGO_ENABLED=0 GOOS=linux GOARCH=$goarch GOCACHE="$cache/go" \
  go build -trimpath -o "$staging/bin/probe-go" probe.go)

# Files in the work directory's lower layer, so tests can modify and delete files that existed at boot.
echo "base" > "$staging/work-base/existing.txt"
echo "base" > "$staging/work-base/doomed.txt"

python3 "$guest/mkinitrd.py" "$staging" "$out/initrd.cpio.gz"

# The disk for a service's file changes: sparse, without a journal (it lives for one test case), and with
# its inode tables written now, so that the kernel does not write them in the background during a test.
rm -f "$out/upper.ext4"
mke2fs -q -F -t ext4 -O ^has_journal -N 16384 -E lazy_itable_init=0 -L pbt-upper "$out/upper.ext4" 1G
echo "built $out/Image, $out/initrd.cpio.gz ($(du -h "$out/initrd.cpio.gz" | cut -f1)) and $out/upper.ext4 ($(du -h "$out/upper.ext4" | cut -f1) of 1G)"
