#!/bin/bash
# usage: run_spikes.sh <dataset> <reps>   -> results/<dataset>_spike.jsonl
D=$1; REPS=${2:-5}
cd /tmp/claude-0/s/146711788206/scratchpad/explore-rust
G=oracularityofnoerm_-240218793
P=/home/user/stellaris-dashboard/.venv/bin/python
WT=/home/user/stellaris-dashboard/.claude/worktrees/agent-a762766d825618fcd
mkdir -p results out/$D
OUT=results/${D}_spike.jsonl; : > $OUT
for i in pyn py pyo rs; do
  prlimit --as=4294967296 -- $P bench/bench_spike.py $D/db/$G.db fixtures/$D $G $REPS out/$D $i >> $OUT 2>&1
done
prlimit --as=4294967296 -- $WT/tools/serve_spike/target/release/spike_bench $D/db/$G.db fixtures/$D/mapping.json fixtures/$D/templates.json fixtures/$D/types.json $G $REPS out/$D >> $OUT 2>&1
# parity of the in-process impls (py vs rs) in one process
prlimit --as=4294967296 -- $P bench/bench_spike.py $D/db/$G.db fixtures/$D $G 1 out/$D py rs 2>&1 | grep parity >> $OUT
