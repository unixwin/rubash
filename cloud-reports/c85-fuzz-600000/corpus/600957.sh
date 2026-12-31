x=ax
! false && {
  case "$x$1" in
    a*|b*)
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          (
            (
              {
                read -r v
                x+=z
                printf '%s ' "9:$x:$v"
                :
              } >>out 2>&1 <<<"in-$x"
              echo "fd:$?"
              cat out
            ) &
            wait -n -p who
            echo "wait:$?:${who:+set}"
          )
        }
        inner a "$x"
        echo "fn:$?:$x"
      }
      outer ab "$x"
    ;;
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
} || echo "fallback:$?"
