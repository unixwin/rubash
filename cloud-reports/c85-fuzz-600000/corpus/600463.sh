x=by
case "$x$1" in
  [ab]*)
    {
      read -r v
      (
        set -m
        (
          i=0
          while (( i < 2 )); do
            (( ++i ))
            if (( i > 1 )); then break; fi
            printf '<%s>\n' "12:$x"
            echo "err:$x" >&2
            echo "iter:$?:$i"
          done
          exit "$?"
        ) &
        wait
        echo "wait:$?"
      )
    } 3>&1 >out 2>&3 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
exit "$?"
