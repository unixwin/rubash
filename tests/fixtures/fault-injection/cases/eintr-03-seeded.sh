# arm: eintr
# about: seeded EINTR storms (FaultPlan::seeded) over a read loop plus an external wait; every seed must reproduce the GNU fault-free run
# gnu-source: lib/sh/zread.c zread (EINTR retry); jobs.c:3064 wait_for
# seeds: eintr 0x3301 0x3302 0x3303 0x3304 0x3305
# needs: ok input.txt
count=0; while IFS= read -r item; do count=$((count + 1)); done < input.txt
./ok /d /c exit 0
echo "count=$count rc=$?"
