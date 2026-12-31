x=ax
case "$x$1" in
  a*|b*)
    v=$(
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          (
            set -m
            (
              trap 'echo "RETURN:$?:$x" >&2' RETURN
              {
                (( n+=1 ))
                printf '%s ' "67:$x"
                (exit 3)
              } >out 2>&1
              echo "fd:$?"
              while IFS= read -r v; do echo "file:$v"; done <out
              trap - RETURN
            ) &
            wait %1
            echo "wait:$?"
          )
          return "$?"
        }
        ! inner b
        echo "fn:$?:$x"
      }
      outer "$x" b
    )
    echo "sub:$?:$v"
  ;;
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
