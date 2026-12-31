x=by
trap 'echo "EXIT:$?:$x"' EXIT
case "$x$1" in
  a*|b*)
    i=0
    while (( i < 3 )); do
      (( ++i ))
      if (( i == 2 )); then continue; fi
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          (
            set -m
            (
              {
                (( n+=1 ))
                printf '%s\0' "93:$x:$v"
                (exit 5)
              } | while IFS= read -r v; do echo "pipe:$v"; done
              echo "pipe:$?"
              exit 3
            ) &
            wait %1
            echo "wait:$?"
          )
        }
        ! inner "$x" next
        echo "fn:$?:$x"
      }
      outer "$x" b
      :
    done
  ;;
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
