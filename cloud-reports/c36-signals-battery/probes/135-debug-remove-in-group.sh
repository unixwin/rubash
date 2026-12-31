set -T
trap 'echo seen' DEBUG
( trap - DEBUG; echo child )
echo parent
