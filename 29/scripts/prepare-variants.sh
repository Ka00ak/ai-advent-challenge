#!/usr/bin/env bash
# Import every GGUF quantization from one LM Studio model directory as its own
# loadable model. LM Studio's `lms load` can only address a base model key, so
# variants of one model ("qwen/qwen3-1.7b@q4_k_m") are not individually
# loadable. Hard-linking each file into a separate `day29/...` repo makes every
# quantization a first-class model with a unique exact path.
set -euo pipefail

LMS_BIN="${LMS_BIN:-$HOME/.lmstudio/bin/lms}"
DIR="${1:-$HOME/.lmstudio/models/lmstudio-community/Qwen3-1.7B-GGUF}"

if [ ! -d "$DIR" ]; then
  echo "Directory not found: $DIR" >&2
  echo "Usage: $0 /path/to/model-GGUF-directory" >&2
  exit 1
fi

shopt -s nullglob
found=0
for f in "$DIR"/*.gguf; do
  base="$(basename "$f" .gguf)"
  case "$base" in
    *mmproj*|*part*) continue ;;
  esac
  repo="$(printf '%s' "$base" | tr '[:upper:]' '[:lower:]' | tr '_' '-')"
  echo "→ $base  →  day29/$repo"
  "$LMS_BIN" import "$f" --user-repo "day29/$repo" --hard-link -y || true
  found=$((found + 1))
done

if [ "$found" -eq 0 ]; then
  echo "No .gguf files in $DIR" >&2
  exit 1
fi

echo
echo "Installed models:"
"$LMS_BIN" ls --json | python3 -c '
import json, sys
for m in json.load(sys.stdin):
    q = (m.get("quantization") or {}).get("name", "")
    if "qwen3-1.7b" in m["modelKey"].lower() or "qwen3-1.7b" in m.get("path", "").lower():
        print(f"  {m[\"modelKey\"]:<30} {q:<8} {m.get(\"path\", \"\")}")
'
echo
echo "Restart the Day 29 server or press «Обновить модели» in the UI."
