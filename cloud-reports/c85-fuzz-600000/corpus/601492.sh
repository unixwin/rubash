x=ax
{
  read -r v
  i=0
  while (( i < 2 )); do
    (( ++i ))
    case "$x$i" in
      a*)
        [[ $x = a* ]] && {
          printf '%s\0' "40:$x"
          false
        } || echo "fallback:$?"
      ;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    if (( i > 1 )); then continue; fi
    echo "iter:$?:$i"
  done
} 2>&1 >out <<<"in-$x"
echo "fd:$?"
cat out
