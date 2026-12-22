#!/usr/bin/env bash
# Runs a command on the build node with this repository and the engine side by side.
# Usage: scripts/node.sh <workspace-name> '<command>' [timeout seconds]
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
engine=$root/../hecate--fast-vectorized-backtest-engine
name=${1:?workspace name}; command=${2:?command}; limit=${3:-600}
stage=${XDG_CACHE_HOME:-$HOME/.cache}/tquimera-node/$name
here=$(basename "$root")
mkdir -p "$stage/.dccs/bin" "$stage/$here" "$stage/hecate--fast-vectorized-backtest-engine"
cp -u "$root/.dccs/bin/dccs" "$stage/.dccs/bin/dccs"
cp "$root/.dccs/config.json" "$stage/.dccs/config.json"
printf '.dccs/\ntarget\n' > "$stage/.gitignore"
rsync -a --delete --exclude .git --exclude .dccs --exclude target --exclude /runs "$root/" "$stage/$here/"
# Only committed engine code: its working folder can be half changed. rsync keeps the old times of equal files.
export_dir=$(mktemp -d); trap 'rm -rf -- "$export_dir"' EXIT
git -C "$engine" archive HEAD crates Cargo.toml Cargo.lock .cargo | tar -x -C "$export_dir"
rsync -rlpc --delete --exclude target "$export_dir/" "$stage/hecate--fast-vectorized-backtest-engine/"
echo "engine: $(git -C "$engine" log -1 --format='%h %s')"
cd "$stage"
.dccs/bin/dccs run --workspace "tq-$name" --profile rust --timeout "$limit" --wait 110 -- "set -e; cd $here; $command"
