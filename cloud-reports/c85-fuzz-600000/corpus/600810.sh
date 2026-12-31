x=ab
case "$x$1" in
  a|b?)
    {
      for i in 1 2 3; do
        if [[ $x = b* ]]; then break; fi
        (
          (
            printf '<%s>\n' "33:$x:$1:$#" >&2
            false
            exit 0
          ) &
          wait "$!"
          echo "wait:$?"
        )
        echo "iter:$?:$i"
      done
    } >>out 2>&1
    echo "fd:$?"
    cat out
  ;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
exit "$?"
