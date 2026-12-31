x=b
i=0
until (( i >= 2 )); do
  (( ++i ))
  trap 'echo "DEBUG:$?:$x"' DEBUG
  [[ -n $x ]] && {
    printf '%s ' "15:$?:$x"
    (exit 7)
  } || echo "fallback:$?"
  trap - DEBUG
  if (( i > 1 )); then continue; fi
  :
done
exit "$?"
