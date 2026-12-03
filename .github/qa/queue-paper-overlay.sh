#!/usr/bin/env bash
set -euo pipefail
old=8fa4db64a9bb943520259ea95331a303ba788f21
git grep -lz -F "$old" -- Cargo.toml Cargo.lock ':(glob)**/Cargo.toml' | xargs -0 sed -i "s/$old/$GRID_FRAMEWORK/g"
cargo metadata --locked --format-version 1 > "$RUNNER_TEMP/gridcraft-queue-paper-graph.json"
python - "$RUNNER_TEMP/gridcraft-queue-paper-graph.json" "$GRID_FRAMEWORK" <<'PY'
import json
import sys

graph = json.load(open(sys.argv[1], encoding="utf-8-sig"))
for crate in ("craft-print", "craft-pages"):
    package, = [p for p in graph["packages"] if p["name"] == crate]
    assert package["source"].endswith("#" + sys.argv[2]), (crate, package["source"])
PY
