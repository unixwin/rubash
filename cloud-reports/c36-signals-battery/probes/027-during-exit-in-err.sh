trap 'echo exit-$?' EXIT
trap 'echo err-$?; exit 16' ERR
false
echo unreachable
