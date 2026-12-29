#!/usr/bin/env bash

set -e

# 切換至專案根目錄
SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

# 建置 USB Bridge 與 CLI（正常顯示編譯進度）
cargo build \
    -p sdt-usb-bridge \
    -p sdt-cli \
    --features sdt-cli/termux-provider

# 設定 USB Bridge 路徑
export SDT_USB_BRIDGE_PATH="$PWD/target/debug/sdt-usb-bridge"

# USB Bridge 診斷日誌
mkdir -p "$PWD/logs"
export SDT_USB_BRIDGE_LOG="$PWD/logs/usb-bridge.log"

# 清除畫面
clear

# 靜默啟動 CLI
exec cargo run --quiet \
    -p sdt-cli \
    --features termux-provider
