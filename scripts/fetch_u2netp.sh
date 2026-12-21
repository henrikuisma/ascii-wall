#!/usr/bin/env bash
set -euo pipefail

# Downloads the lightweight U2-NetP ONNX model (~4.7 MB) for offline Windows & Linux
# background removal builds (`cargo build --release --features embed-u2netp`).

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
MODEL_DIR="$ROOT_DIR/assets/models"
MODEL_PATH="$MODEL_DIR/u2netp.onnx"
MODEL_URL="https://github.com/danielgatis/rembg/releases/download/v0.0.0/u2netp.onnx"

mkdir -p "$MODEL_DIR"

if [ -f "$MODEL_PATH" ] && [ "$(wc -c < "$MODEL_PATH")" -gt 4000000 ]; then
  echo "u2netp.onnx already present at $MODEL_PATH"
  exit 0
fi

echo "Downloading u2netp.onnx (~4.7 MB)..."
curl -fL "$MODEL_URL" -o "$MODEL_PATH.tmp"
mv "$MODEL_PATH.tmp" "$MODEL_PATH"
ls -lh "$MODEL_PATH"
