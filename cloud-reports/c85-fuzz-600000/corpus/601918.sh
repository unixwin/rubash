x=ax
case "$x$1" in
  a*)
    (
      (
        {
          read -r v
          printf '%s ' "65:$x:$v" >&2
          (( n % 2 ))
        } 2>&1 >out <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        exit "$?"
      ) &
      wait
      echo "wait:$?"
    )
  ;;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
