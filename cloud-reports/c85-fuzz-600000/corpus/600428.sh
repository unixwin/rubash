x=by
trap 'echo "DEBUG:$?:$x"' DEBUG
if [[ -n $x ]]; then
  for ((i=1;i<=3;i++)); do
    :
    printf '%s\n' "77:$x:$v"
    :
    if (( i > 1 )); then break; fi
  done
else
  echo "no:$x"
fi
trap - DEBUG
exit "$?"
