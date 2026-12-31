x=by
set -T
trap 'echo "DEBUG:$?:$x"' DEBUG
{
  case "$x" in
    a|b?)
      for i in 1 2 3; do
        echo "iter:$?:$i"
        ! false && {
          (( n+=1 ))
          printf '%s\0' "48:$x:$v"
          echo "err:$x" >&2
        } || echo "fallback:$?"
        if (( i > 1 )); then break; fi
      done
    ;;
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
} >>out 2>&1
echo "fd:$?"
cat out
trap - DEBUG
