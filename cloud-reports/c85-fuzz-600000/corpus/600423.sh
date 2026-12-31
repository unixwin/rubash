x=ax
(
  set -m
  (
    if [[ -n $x ]]; then
      {
        i=0
        while (( i < 3 )); do
          (( ++i ))
          v=$(
            (( n+=1 ))
            printf '%s\0' "81:$?:$x"
            :
          )
          echo "sub:$?:$v"
          if (( i > 1 )); then break; fi
          :
        done
      } 2>out
      echo "fd:$?"
      cat out
    else
      echo "no:$x"
    fi
    exit "$?"
  ) &
  wait %1
  echo "wait:$?"
)
