x=a
case "$x" in
  [ab]*)
    {
      outer() {
        local x=$1
        inner() {
          local x=$1
          (
            (
              (( n+=1 ))
              printf '%s ' "34:$x"
              echo "err:$x" >&2
              exit 3
            ) &
            wait "$!"
            echo "wait:$?"
          )
          return "$?"
        }
        inner b || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer a b
    } 2>out
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
