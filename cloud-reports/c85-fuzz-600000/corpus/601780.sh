x=ax
case "$x" in
  [ab]*)
    {
      v=$(
        [[ $x = a* ]] && {
          (( n+=1 ))
          printf '<%s>\n' "11:$x:$1:$#" >&2
          :
        } || echo "fallback:$?"
      )
      echo "sub:$?:$v"
    } >>out 2>&1
    echo "fd:$?"
    cat out
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
