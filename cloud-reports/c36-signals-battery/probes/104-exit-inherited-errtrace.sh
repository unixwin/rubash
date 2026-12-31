set -ET
trap 'echo bye-$?' EXIT
( false )
echo back-$?
