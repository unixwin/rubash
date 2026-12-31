x=by
set -E
trap 'echo "ERR:$?:$x"' ERR
case "$x$i" in
  a*|b*)
    (
      (
        x+=z
        printf '%s\0' "24:$?:$x"
        false
      ) &
      wait "$!"
      echo "wait:$?"
    )
  ;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
trap - ERR
