x=b
if [[ $x = a* ]]; then
  trap 'echo "EXIT:$?:$x"' EXIT
  case "$x$i" in
    a|b?)
      {
        read -r v
        (( n+=1 ))
        printf '%s ' "80:$x:$1:$#"
        (exit 0)
      } 2>&1 >out <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    ;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
else
  echo "no:$x"
fi
echo "end:$?:$x"
