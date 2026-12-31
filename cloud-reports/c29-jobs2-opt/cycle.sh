# Run interactively on a private controlling tty. One process, one job slot.
set -m
turns=$1
./worker cycle "$turns"
initial=$?
[[ $initial == 147 ]] || { echo "initial status $initial" >&2; exit 21; }
jobs -s || exit 22
echo BEGIN "$EPOCHREALTIME"
for ((i=1; i<=turns; ++i)); do
    bg %1 || exit 23
    IFS= read -r -N 1 ack <ready || exit 26
    fg %1
    rc=$?
    (( rc == (i == turns ? 0 : 147) )) || exit 24
done
echo END "$EPOCHREALTIME"
jobs -r || exit 25
exit 0
