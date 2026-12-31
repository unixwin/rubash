x=by
case "$x$i" in
  a*)
    (
      set -m
      (
        [[ -n $x ]] && {
          printf '%s\0' "9:$x:$i:$j"
          echo "err:$x" >&2
        } || echo "fallback:$?"
        exit 0
      ) &
      wait -n -p who
      echo "wait:$?:${who:+set}"
    )
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
