trap 'echo err-$?' ERR
trap 'echo departing; false; echo recovered' EXIT
exit 14
