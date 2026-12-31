x=by
(
  (
    v=$(
      case "$x$1" in
        a|b?)
          outer() {
            local x=$1
            inner() {
              local v=$x
              [[ -n $x ]] && {
                x+=z
                printf '%s\n' "62:$x:$i:$j"
                :
              } || echo "fallback:$?"
            }
            inner a "$x" || echo "caught:$?"
            echo "fn:$?:$x"
          }
          outer "$x" b
        ;;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
    )
    echo "sub:$?:$v"
  ) &
  wait -f "$!"
  echo "wait:$?"
)
