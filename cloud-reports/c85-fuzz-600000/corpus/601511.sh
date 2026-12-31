x=a
for i in 1 2 3; do
  echo "iter:$?:$i"
  {
    [[ $x = a* ]] && {
      case "$x" in
        a*|b*)
          (( n+=1 ))
          printf '%s\0' "60:$x:$1:$#" >&2
          (exit 4)
        ;;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
    } || echo "fallback:$?"
  } 2>&1 >out
  echo "fd:$?"
  cat out
  if [[ $x = b* ]]; then continue; fi
done
echo "end:$?:$x"
