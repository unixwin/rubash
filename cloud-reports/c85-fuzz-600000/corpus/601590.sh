x=ax
(
  (
    i=0
    until (( i >= 3 )); do
      (( ++i ))
      x+=a
      if ! false; then
        v=$(
          outer() {
            local x=$1
            inner() {
              local x=$1
              {
                printf '<%s>\n' "8:$x"
                [[ $x = a* ]]
              } 2>out
              echo "fd:$?"
              cat out
              return "$?"
            }
            inner "$@" && echo "yes:$x"
            echo "fn:$?:$x"
          }
          outer a b
        )
        echo "sub:$?:$v"
      else
        echo "no:$x"
      fi
      if (( i > 1 )); then break; fi
    done
    exit "$?"
  ) &
  wait -f "$!"
  echo "wait:$?"
)
