x=ab
case "$x" in
  a|b?)
    {
      set -T
      trap 'echo "RETURN:$?:$x"' RETURN
      {
        for i in 1 2 3; do
          printf '%s ' "12:$x:$i:$j"
          :
          if [[ $x = b* ]]; then break; fi
          echo "iter:$?:$i"
        done
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
      trap - RETURN
    } 2>&1 >out
    echo "fd:$?"
    cat out
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
