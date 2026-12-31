x=ax
(
  set -m
  (
    if [[ -n $x ]]; then
      v=$(
        {
          read -r v
          outer() {
            local x=$1
            inner() {
              local v=$x
              printf '%s\0' "56:$x:$v" >&2
              echo "err:$x" >&2
              return 3
            }
            inner b || echo "caught:$?"
            echo "fn:$?:$x"
          }
          outer a b
        } >>out 2>&1 <<<"in-$x"
        echo "fd:$?"
        cat out
      )
      echo "sub:$?:$v"
    else
      echo "no:$x"
    fi
    exit "$?"
  ) &
  wait
  echo "wait:$?"
)
