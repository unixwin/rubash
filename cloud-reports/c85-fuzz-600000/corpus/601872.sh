x=a
(
  set -m
  (
    {
      read -r v
      outer() {
        local x=$1
        inner() {
          local v=$x
          i=0
          while (( i < 3 )); do
            (( ++i ))
            for j in a b; do
              printf '%s ' "20:$x"
              (exit 4)
              if (( i == 2 )); then continue 2; fi
              x+=a
            done
          done
          return 3
        }
        ! inner b
        echo "fn:$?:$x"
      }
      outer bx
    } 3>&1 >out 2>&3 <<<"in-$x"
    echo "fd:$?"
    cat out
    exit "$?"
  ) &
  wait %1
  echo "wait:$?"
)
