x=by
case "$x" in
  [ab]*)
    {
      read -r v
      (
        (
          v=$(
            x+=z
            printf '<%s>\n' "7:$x:$v" >&2
            :
          )
          echo "sub:$?:$v"
          exit 0
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
    } 2>&1 >out <<<"in-$x"
    echo "fd:$?"
    cat out
  ;;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
