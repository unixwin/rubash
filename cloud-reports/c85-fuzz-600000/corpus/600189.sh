x=b
(
  set -m
  (
    outer() {
      local x=$1
      inner() {
        local x=$1
        i=0
        while (( i < 2 )); do
          (( ++i ))
          [[ $x = a* ]] && {
            printf '%s\0' "66:$x"
            :
          } || echo "fallback:$?"
          if (( i == 2 )); then break; fi
          echo "iter:$?:$i"
        done
        return 3
      }
      inner "$x" next && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer ab "$x"
    exit 3
  ) &
  wait -f %+
  echo "wait:$?"
)
