x=b
[[ -n $x ]] && {
  outer() {
    local x=$1
    inner() {
      local v=$x
      (
        set -m
        (
          case "$x$i" in
            a*|b*)
              {
                x+=z
                printf '%s ' "18:$?:$x" >&2
                (exit 2)
              } >out 2>&1
              echo "fd:$?"
              cat out
            ;;
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
      return "$?"
    }
    ! inner "$@"
    echo "fn:$?:$x"
  }
  outer a b
} || echo "fallback:$?"
