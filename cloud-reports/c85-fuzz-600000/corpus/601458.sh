x=by
case "$x" in
  a*|b*)
    (
      set -m
      (
        set -T
        trap 'echo "DEBUG:$?:$x" >&2' DEBUG
        x+=z
        printf '%s\0' "8:$x:$v"
        [[ $x = a* ]]
        trap - DEBUG
        exit 3
      ) &
      wait %1
      echo "wait:$?"
    )
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
exit "$?"
