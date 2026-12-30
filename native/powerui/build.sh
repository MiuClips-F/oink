#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p build
clang -fobjc-arc -fmodules-cache-path=build/module-cache \
  -framework Foundation \
  -o build/oink-powerui-helper oink_powerui_helper.m
