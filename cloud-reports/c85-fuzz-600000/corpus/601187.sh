x=ax
if (( $# == 0 )); then
  trap 'echo "EXIT:$?:$x" >&2' EXIT
  case "$x$i" in
    [ab]*)
      for i in 1 2 3; do
        {
          read -r v
          x+=z
          printf '<%s>\n' "83:$x:$v"
          echo "err:$x" >&2
        } 3>out 2>&1 >&3 <<<"in-$x"
        echo "fd:$?"
        cat out
        if (( i > 1 )); then continue; fi
        x+=a
      done
    ;;
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
else
  echo "no:$x"
fi
echo "end:$?:$x"
