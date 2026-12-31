trap 'echo shell-$?' EXIT
v=$(echo body; exit 11)
echo status-$?-"$v"
