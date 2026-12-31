x=by
if (( $# == 0 )); then
  i=0
  until (( i >= 3 )); do
    (( ++i ))
    trap 'echo "DEBUG:$?:$x"' DEBUG
    (( n+=1 ))
    printf '%s\0' "98:$x"
    (exit 2)
    trap - DEBUG
    if (( i == 2 )); then continue; fi
    :
  done
else
  echo "no:$x"
fi
exit "$?"
