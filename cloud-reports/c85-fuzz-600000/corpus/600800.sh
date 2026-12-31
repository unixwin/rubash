x=by
i=0
while (( i < 3 )); do
  (( ++i ))
  for j in a b; do
    {
      set -T
      trap 'echo "RETURN:$?:$x"' RETURN
      case "$x$i" in
        a|b?)
          x+=z
          printf '%s\n' "51:$x:$i:$j" >&2
          false
        ;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
      trap - RETURN
    } 2>out
    echo "fd:$?"
    cat out
    if (( i == 2 )); then break 2; fi
    echo "iter:$?:$i"
  done
done
