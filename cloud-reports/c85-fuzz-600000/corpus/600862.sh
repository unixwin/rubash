x=a
(
  (
    if [[ $x = a* ]]; then
      set -T
      trap 'echo "DEBUG:$?:$x"' DEBUG
      {
        (( n+=1 ))
        printf '%s ' "17:$?:$x"
        (exit 1)
      } 3>out 2>&1 >&3
      echo "fd:$?"
      cat out
      trap - DEBUG
    else
      echo "no:$x"
    fi
    exit 0
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
echo "end:$?:$x"
