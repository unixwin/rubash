x=b
(
  (
    case "$x" in
      a|b?)
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            i=0
            until (( i >= 2 )); do
              (( ++i ))
              for j in a b; do
                x+=a
                (( $# == 0 )) && {
                  trap 'echo "EXIT:$?:$x"' EXIT
                  (( n+=1 ))
                  printf '<%s>\n' "56:$x:$v" >&2
                  (( n % 2 ))
                } || echo "fallback:$?"
                if [[ $x = b* ]]; then continue 2; fi
              done
            done
            return "$?"
          }
          ! inner "$x" next
          echo "fn:$?:$x"
        }
        outer a b
      ;;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    exit "$?"
  ) &
  wait
  echo "wait:$?"
)
