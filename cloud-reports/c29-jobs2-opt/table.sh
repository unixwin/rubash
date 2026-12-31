# Arguments from run.py: shape, number of jobs, loop count.
set +m
shape=$1
if [[ $shape == stopped ]]; then set -m; fi
n=$2
loops=$3
pids=
for ((i=0; i<n; ++i)); do
    if (( i == 0 )); then
        ./worker needle &
    else
        ./worker other &
    fi
    pids="$pids $!"
done
IFS= read -r -N "$n" tokens <ready || exit 10
[[ ${#tokens} == "$n" ]] || exit 11
if [[ $shape == stopped ]]; then
    kill -STOP $pids || exit 12
    /bin/sleep 0.02
fi

# Keep the initial PID set and an untimed example of the requested selection.
jobs -p || exit 13
echo CHECK
case $shape in
    jobs)       jobs ;;
    long)       jobs -l ;;
    pid)        jobs -p ;;
    stopped|reject) jobs -s ;;
    slot)       jobs -p %1 ;;
    scan)       jobs -p '%?needle' ;;
    *)          jobs -r ;;
esac || exit 14

# Parse the entire case before taking either timestamp.
{
    echo BEGIN "$EPOCHREALTIME"
    case $shape in
        jobs)      for ((i=0; i<loops; ++i)); do jobs    || exit 15; done ;;
        long)      for ((i=0; i<loops; ++i)); do jobs -l || exit 15; done ;;
        pid)       for ((i=0; i<loops; ++i)); do jobs -p || exit 15; done ;;
        running)   for ((i=0; i<loops; ++i)); do jobs -r || exit 15; done ;;
        stopped|reject)
                   for ((i=0; i<loops; ++i)); do jobs -s || exit 15; done ;;
        slot)      for ((i=0; i<loops; ++i)); do jobs -p %1 || exit 15; done ;;
        scan)      for ((i=0; i<loops; ++i)); do jobs -p '%?needle' || exit 15; done ;;
        mark)      for ((i=0; i<loops; ++i)); do disown -h %1 || exit 15; done ;;
        control)   for ((i=0; i<loops; ++i)); do : || exit 15; done ;;
        disown)    for pid in $pids; do disown "$pid" || exit 16; done ;;
        wait-all)  printf %s "$tokens" >gate && wait || exit 17 ;;
        wait-list) printf %s "$tokens" >gate && wait $pids || exit 17 ;;
        wait-each) printf %s "$tokens" >gate || exit 17
                   for pid in $pids; do wait "$pid" || exit 17; done ;;
        *)         exit 18 ;;
    esac >/dev/null
    echo END "$EPOCHREALTIME"
}
case $shape in
    wait-*|disown) ;;
    *) (( i == loops )) || exit 20 ;;
esac

case $shape in
    wait-*) jobs -r ;;
    *)
        jobs -p
        if [[ $shape == stopped ]]; then
            kill -CONT $pids || exit 19
            /bin/true
        fi
        printf %s "$tokens" >gate
        wait ;;
esac
