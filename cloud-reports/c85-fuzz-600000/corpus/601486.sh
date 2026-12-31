x=by
case "$x$i" in
  [ab]*)
    v=$(
      (
        (
          {
            read -r v
            x+=z
            printf '<%s>\n' "59:$x" >&2
            [[ $x = a* ]]
          } 3>out 2>&1 >&3 <<<"in-$x"
          echo "fd:$?"
          cat out
          exit 3
        ) &
        wait
        echo "wait:$?"
      )
    )
    echo "sub:$?:$v"
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
