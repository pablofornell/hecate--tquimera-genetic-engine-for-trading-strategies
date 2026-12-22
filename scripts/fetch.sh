#!/usr/bin/env bash
# Copies one file from a build-node workspace to this machine, through the job log, and checks its SHA-256.
# Usage: scripts/fetch.sh <workspace-name> <path in the workspace> <local file>
set -euo pipefail
name=${1:?workspace name}; from=${2:?path}; to=${3:?local file}
cd "${XDG_CACHE_HOME:-$HOME/.cache}/tquimera-node/$name"
work=$(mktemp -d); trap 'rm -rf -- "$work"' EXIT
.dccs/bin/dccs run --workspace "tq-$name" --profile rust --timeout 100 --wait 100 -- \
  "sha256sum '$from' | sed 's/^/##/'; xz -6 -c '$from' | base64 -w 120 | sed 's/^/@@/'" > "$work/first" 2>&1 || { tail -n 5 "$work/first"; exit 1; }
job=$(grep -oE 'job [0-9a-f]{12}' "$work/first" | head -1 | cut -c5-)
python3 - "$job" "$work/file.xz" "$work/sum" <<'P'
import base64, re, subprocess, sys
job, out, digest = sys.argv[1:]
offset, text = 0, b""
while True:
    part = subprocess.run([".dccs/bin/dccs", "logs", job, "--offset", str(offset)], capture_output=True, check=True).stdout
    end = list(re.finditer(rb"\n?\[next_offset=(\d+), eof=(\w+)\]\s*$", part))[-1]
    text += part[: end.start()]
    if end[2] == b"true" or int(end[1]) == offset:
        break
    offset = int(end[1])
text = text.replace(b"\n", b"")
open(digest, "wb").write(re.search(rb"##([0-9a-f]{64})", text)[1])
open(out, "wb").write(base64.b64decode(b"".join(re.findall(rb"@@([A-Za-z0-9+/=]+)", text))))
P
xz -dc "$work/file.xz" > "$work/file"
[ "$(sha256sum "$work/file" | cut -c1-64)" = "$(cat "$work/sum")" ] || { echo "the copy is not equal"; exit 1; }
install -m 755 "$work/file" "$to"; echo "$to: $(cut -c1-16 "$work/sum")"
