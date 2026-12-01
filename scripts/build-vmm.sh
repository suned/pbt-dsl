#!/usr/bin/env bash
# Builds the VM driver `pbt-vmm` (ADR 0007). On macOS it is signed with the virtualization entitlement,
# without which Virtualization.framework refuses to run it.
set -euo pipefail
cargo build -p pbt-vmm
if [ "$(uname)" = Darwin ]; then
  codesign --force --sign - --entitlements crates/pbt-vmm/vmm.entitlements target/debug/pbt-vmm
fi
