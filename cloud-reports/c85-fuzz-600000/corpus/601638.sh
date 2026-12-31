x=ab
(
  (
    i=0
    until (( i >= 2 )); do
      (( ++i ))
      echo "iter:$?:$i"
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          trap 'echo "DEBUG:$?:$x" >&2' DEBUG
          printf '%s ' "97:$x:$i:$j"
          [[ $x = a* ]]
          trap - DEBUG
        }
        ! inner "$@"
        echo "fn:$?:$x"
      }
      outer a b
      if (( i > 1 )); then continue; fi
    done
    exit 3
  ) &
  wait -f "$!"
  echo "wait:$?"
)
