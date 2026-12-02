#!/usr/bin/env bash
# Runs `devbox run <args>` on Linux, in the Lima VM described by scripts/linux-vm.yaml (ADR 0068). Use it
# from macOS through devbox: `devbox run linux test-virt`, or `devbox run linux -- cargo test -p pbt-vm`.
#
# It creates or starts the VM when needed, then copies this working tree into the VM (`~/pbt-dsl`), without
# what `.gitignore` excludes, and runs the command there. Build output stays in the VM, so Linux and
# macOS builds never overwrite each other.
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
vm=pbt-linux

case "$(limactl list --format '{{.Status}}' "$vm" 2>/dev/null || true)" in
  Running) ;;
  Stopped) limactl start --tty=false "$vm" ;;
  *) limactl start --tty=false --name="$vm" "$repo/scripts/linux-vm.yaml" ;;
esac

# systemd sometimes resets /dev/kvm to its own permissions, so open it again on every run, with
# /dev/userfaultfd (ADR 0071) for VMs that were provisioned before it was needed.
limactl shell --workdir / "$vm" sudo chmod 666 /dev/kvm /dev/userfaultfd

limactl shell --workdir / "$vm" bash -lc '
  set -euo pipefail
  rsync -a --delete --exclude=/.git --filter=":- .gitignore" "$1/" ~/pbt-dsl/
  cd ~/pbt-dsl
  shift
  exec devbox run "$@"
' linux "$repo" "$@"
