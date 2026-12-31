x=ax
case "$x$i" in
  a|b?)
    v=$(
      (
        (
          {
            read -r v
            x+=z
            printf '%s ' "92:$x:$i:$j"
            (exit 4)
          } >>out 2>&1 <<<"in-$x"
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          exit "$?"
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
    )
    echo "sub:$?:$v"
  ;;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
