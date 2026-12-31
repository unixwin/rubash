x=by
case "$x" in
  a*|b*)
    [[ -n $x ]] && {
      (
        set -m
        (
          {
            outer() {
              local x=$1
              inner() {
                local -i n=$#
                x+=z
                printf '%s\0' "57:$x:$v"
                false
                return 0
              }
              ! inner a "$x"
              echo "fn:$?:$x"
            }
            outer "$x" b
          } &>out
          echo "fd:$?"
          cat out
          exit "$?"
        ) &
        wait "$!"
        echo "wait:$?"
      )
    } || echo "fallback:$?"
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
