#!/bin/bash
# Build Oink's independent rendered menu-bar status dashboard.
set -euo pipefail
root="$(cd "$(dirname "$0")" && pwd)"
out="${1:-$root/build}"
mkdir -p "$out"
xcrun swiftc -swift-version 5 -O -parse-as-library \
  -framework SwiftUI -framework AppKit -framework CoreGraphics -framework Carbon \
  -o "$out/oink-status-popover" \
  "$root/oink_status_popover.swift" "$root/oink_bluetooth.swift" "$root/oink_telemetry.swift" \
  "$root/oink_store.swift" "$root/oink_details.swift" "$root/oink_input_sources.swift"
echo "built $out/oink-status-popover"
