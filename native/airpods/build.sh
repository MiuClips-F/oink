#!/bin/bash
# Build Oink's independent AirPods conversation-detection helper.
set -euo pipefail
root="$(cd "$(dirname "$0")" && pwd)"
out="${1:-$root/build}"
mkdir -p "$out"
clang -dynamiclib -fobjc-arc -framework Foundation -framework Security \
  -o "$out/liboink-airpods-context.dylib" "$root/oink_airpods_context.m"
clang -fobjc-arc -framework Foundation -framework CoreAudio -framework AudioToolbox \
  -o "$out/oink-airpods-helper" "$root/oink_airpods_helper.m"
"$out/oink-airpods-helper" --self-test
