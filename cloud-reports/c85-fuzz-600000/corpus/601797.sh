x=ax
{
  read -r v
  i=0
  while (( i < 2 )); do
    (( ++i ))
    for j in a b; do
      case "$x" in
        [ab]*)
          trap 'echo "EXIT:$?:$x" >&2' EXIT
          v=$(
            printf '%s ' "39:$x:$v"
            false
          )
          echo "sub:$?:$v"
        ;;
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
      if (( i > 1 )); then break 2; fi
      x+=a
    done
  done
} 2>out <<<"in-$x"
echo "fd:$?"
cat out
echo "end:$?:$x"
