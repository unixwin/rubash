set -E
trap 'echo inherited-$?' ERR
( trap - ERR; false )
echo caller-$?
