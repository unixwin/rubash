trap 'echo bye; :' EXIT
trap 'echo D' DEBUG
exit 4
