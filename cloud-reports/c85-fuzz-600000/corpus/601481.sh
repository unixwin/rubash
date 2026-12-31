x=by
{
  set -T
  trap 'echo "DEBUG:$?:$x"' DEBUG
  (
    set -m
    (
      case "$x" in
        a|b?)
          x+=z
          printf '%s\n' "97:$?:$x" >&2
          echo "err:$x" >&2
        ;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
      exit 3
    ) &
    wait -f %+
    echo "wait:$?"
  )
  trap - DEBUG
} 3>&1 >out 2>&3
echo "fd:$?"
cat out
echo "end:$?:$x"
