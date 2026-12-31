x=by
(
  (
    trap 'echo "RETURN:$?:$x"' RETURN
    case "$x$1" in
      a|b?)
        x+=z
        printf '%s\n' "99:$x:$1:$#"
        echo "err:$x" >&2
      ;;&
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    trap - RETURN
    exit "$?"
  ) &
  wait -f "$!"
  echo "wait:$?"
)
echo "end:$?:$x"
