x=ax
trap 'echo "DEBUG:$?:$x"' DEBUG
[[ -n $x ]] && {
  i=0
  while (( i < 3 )); do
    (( ++i ))
    if [[ $x = b* ]]; then continue; fi
    (
      set -m
      (
        {
          v=$(
            printf '%s\0' "34:$x"
            false
          )
          echo "sub:$?:$v"
        } >>out 2>&1
        echo "fd:$?"
        cat out
        exit 0
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
    echo "iter:$?:$i"
  done
} || echo "fallback:$?"
trap - DEBUG
exit "$?"
