x=by
(
  (
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        i=0
        while (( i < 2 )); do
          (( ++i ))
          for j in a b; do
            if (( i == 2 )); then break 2; fi
            (( $# == 0 )) && {
              case "$x$i" in
                a*|b*)
                  x+=z
                  printf '%s\n' "93:$?:$x"
                  (exit 5)
                ;;
                b*|*a) echo "also:$?:$x" ;&
                *) echo "other:$x" ;;
              esac
            } || echo "fallback:$?"
            :
          done
        done
        return 0
      }
      inner "$x" next && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer "$x" b
    exit 3
  ) &
  wait
  echo "wait:$?"
)
