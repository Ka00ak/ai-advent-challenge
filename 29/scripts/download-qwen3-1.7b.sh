#!/usr/bin/env bash
# Download Qwen3-1.7B in Q4_K_M, Q6_K and Q8_0 from Hugging Face and import each
# quantization as a separate loadable model for Day 29.
set -euo pipefail

LMS_BIN="${LMS_BIN:-$HOME/.lmstudio/bin/lms}"
MODELS="${LMS_MODELS_DIR:-$HOME/.lmstudio/models}"
DIR="$MODELS/lmstudio-community/Qwen3-1.7B-GGUF"
BASE_URL="https://huggingface.co/lmstudio-community/Qwen3-1.7B-GGUF/resolve/main"

mkdir -p "$DIR"

for q in Q4_K_M Q6_K Q8_0; do
  file="$DIR/Qwen3-1.7B-$q.gguf"
  if [ ! -f "$file" ]; then
    echo "↓ Qwen3-1.7B-$q.gguf"
    curl -L -C - -o "$file.part" "$BASE_URL/Qwen3-1.7B-$q.gguf"
    mv "$file.part" "$file"
  else
    echo "✓ $file already exists"
  fi
  repo="day29/qwen3-1.7b-$(printf '%s' "$q" | tr '[:upper:]' '[:lower:]' | tr '_' '-')"
  "$LMS_BIN" import "$file" --user-repo "$repo" --hard-link -y || true
done

echo
"$LMS_BIN" ls --json | python3 -c '
import json, sys
for m in json.load(sys.stdin):
    if "qwen3-1.7b" in m["modelKey"].lower():
        q = (m.get("quantization") or {}).get("name", "")
        print(f"  {m[\"modelKey\"]:<30} {q:<8} {m.get(\"path\", \"\")}")
'
