x=b
(
  (
    if (( $# == 0 )); then
      {
        (( n+=1 ))
        printf '%s\n' "72:$x"
        (exit 0)
      } >>out 2>&1
      echo "fd:$?"
      cat out
    else
      echo "no:$x"
    fi
    exit 0
  ) &
  wait -f "$!"
  echo "wait:$?"
)
exit "$?"
