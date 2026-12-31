x=by
(
  (
    case "$x$1" in
      a|b?)
        set -E
        trap 'echo "ERR:$?:$x"' ERR
        [[ $x = a* ]] && {
          {
            read -r v
            v=$(
              x+=z
              printf '<%s>\n' "38:$?:$x" >&2
              :
            )
            echo "sub:$?:$v"
          } 2>&1 >out <<<"in-$x"
          echo "fd:$?"
          cat out
        } || echo "fallback:$?"
        trap - ERR
      ;;&
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    exit "$?"
  ) &
  wait "$!"
  echo "wait:$?"
)
