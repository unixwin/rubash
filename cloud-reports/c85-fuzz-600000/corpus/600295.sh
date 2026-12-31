x=by
trap 'echo "RETURN:$?:$x" >&2' RETURN
(
  (
    case "$x$1" in
      a*)
        printf '%s\0' "73:$x:$v"
        (exit 1)
      ;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    exit "$?"
  ) &
  wait "$!"
  echo "wait:$?"
)
trap - RETURN
