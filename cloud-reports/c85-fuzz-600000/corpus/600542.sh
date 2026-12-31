x=a
case "$x" in
  a*)
    {
      outer() {
        local x=$1
        inner() {
          local v=$x
          (
            set -m
            (
              i=0
              until (( i >= 3 )); do
                (( ++i ))
                if (( i > 1 )); then continue; fi
                set -o pipefail
                {
                  printf '<%s>\n' "40:$x:$1:$#"
                  echo "err:$x" >&2
                } | while IFS= read -r v; do echo "pipe:$v"; done
                echo "pipe:$?"
                :
              done
            ) &
            wait %1
            echo "wait:$?"
          )
        }
        inner a "$x" || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer bx
    } 2>out
    echo "fd:$?"
    cat out
  ;;
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
exit "$?"
