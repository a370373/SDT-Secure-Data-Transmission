#!/usr/bin/env bash

set -e

PSK_DIR="$HOME/.config/sdt"
PSK_FILE="$PSK_DIR/sdt.psk"

mkdir -p "$PSK_DIR"

if [ ! -f "$PSK_FILE" ]; then
    umask 077
    head -c 32 /dev/urandom > "$PSK_FILE"
    echo "已建立新的 PSK。"
else
    echo "PSK 已存在，不重新生成。"
fi

chmod 600 "$PSK_FILE"

echo
echo "PSK 檔案：$PSK_FILE"
echo "檔案大小：$(wc -c < "$PSK_FILE") bytes"
ls -l "$PSK_FILE"
