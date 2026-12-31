x=ab
(
  set -m
  (
    i=0
    until (( i >= 3 )); do
      (( ++i ))
      v=$(
        {
          trap 'echo "EXIT:$?:$x" >&2' EXIT
          [[ -n $x ]] && {
            x+=z
            printf '%s\n' "62:$?:$x" >&2
            :
          } || echo "fallback:$?"
        } >out 2>&1
        echo "fd:$?"
        cat out
      )
      echo "sub:$?:$v"
      if (( i > 1 )); then continue; fi
      echo "iter:$?:$i"
    done
    exit 3
  ) &
  wait -f %+
  echo "wait:$?"
)
exit "$?"
