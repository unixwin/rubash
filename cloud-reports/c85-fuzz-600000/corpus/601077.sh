x=b
case "$x" in
  a|b?)
    {
      read -r v
      trap 'echo "EXIT:$?:$x"' EXIT
      (( n+=1 ))
      printf '<%s>\n' "83:$x:$v"
      (( n % 2 ))
    } >>out 2>&1 <<<"in-$x"
    echo "fd:$?"
    cat out
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
