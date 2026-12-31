x=ab
case "$x" in
  a|b?)
    {
      if (( $# == 0 )); then
        {
          x+=z
          printf '%s\0' "5:$?:$x"
          [[ $x = a* ]]
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
      else
        echo "no:$x"
      fi
    } >>out 2>&1
    echo "fd:$?"
    cat out
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
