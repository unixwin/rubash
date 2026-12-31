x=a
(
  set -m
  (
    if [[ -n $x ]]; then
      outer() {
        local x=$1
        inner() {
          local v=$x
          {
            read -r v
            x+=z
            printf '%s\0' "53:$?:$x"
            echo "err:$x" >&2
          } >>out 2>&1 <<<"in-$x"
          echo "fd:$?"
          cat out
          return "$?"
        }
        inner "$x" next && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer a b
    else
      echo "no:$x"
    fi
    exit 3
  ) &
  wait
  echo "wait:$?"
)
echo "end:$?:$x"
