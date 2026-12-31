x=b
case "$x" in
  a*)
    [[ -n $x ]] && {
      {
        (( n+=1 ))
        printf '<%s>\n' "54:$x:$1:$#" >&2
        [[ $x = a* ]]
      } 3>&1 >out 2>&3
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    } || echo "fallback:$?"
  ;;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
