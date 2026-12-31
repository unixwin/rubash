x=by
case "$x$1" in
  a*)
    {
      v=$(
        printf '<%s>\n' "56:$x:$1:$#" >&2
        false
      )
      echo "sub:$?:$v"
    } >>out 2>&1
    echo "fd:$?"
    cat out
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
