#!/usr/bin/env bash
# Section D of docs/EXPERIMENTS.md for one candle size, on this machine, as a systemd user service. It does not depend on the
# terminal or on the program that starts it. Finished seeds stay: after a stop, the same command goes on.
# Usage: scripts/run-local.sh <folder with tquimera, data.csv and settings.toml> [runs at the same time] [threads of each run]
#   follow: journalctl --user -fu tquimera-search     stop: systemctl --user stop tquimera-search
set -euo pipefail
folder=$(realpath "${1:?folder}"); runs=${2:-1}; threads=${3:-14}
if [ "${4:-}" = work ]; then
  cd "$folder"
  # One line for each run. On a machine with 16 threads one run at a time was the fastest: the memory is the limit.
  # Gold and shuffles take turns, so that a part of the results is useful too.
  for seed in $(seq "$SHUFFLES"); do
    if [ "$seed" -le "$GOLD" ]; then echo "versus --seeds $seed"; fi
    echo "null --kind shuffle --seeds $seed"
  done | xargs -P "$runs" -L 1 sh -c './tquimera experiment "$@" --data data.csv --settings settings.toml --out results' run
  ./tquimera experiment report --out results > /dev/null
  echo "ALL RUNS DONE"; exit
fi
for f in tquimera data.csv settings.toml; do test -f "$folder/$f" || { echo "$folder/$f does not exist"; exit 1; }; done
for n in "${GOLD:-10}" "${SHUFFLES:-19}"; do [[ $n =~ ^[0-9]+$ ]] || { echo "GOLD and SHUFFLES must be whole numbers"; exit 1; }; done
# Low priority and a memory limit: the desktop stays usable, and a problem cannot fill the memory of the machine.
systemd-run --user --collect --unit tquimera-search -p Nice=15 -p MemoryHigh=5G -p MemoryMax=6G -p ManagedOOMPreference=avoid \
  --setenv=RAYON_NUM_THREADS="$threads" --setenv=GOLD="${GOLD:-10}" --setenv=SHUFFLES="${SHUFFLES:-19}" \
  systemd-inhibit --what=sleep:idle:handle-lid-switch --who=TQuimera --why="strategy search" \
  bash "$(realpath "$0")" "$folder" "$runs" "$threads" work
