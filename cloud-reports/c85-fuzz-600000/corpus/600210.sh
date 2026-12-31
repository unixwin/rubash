x=ax
case "$x" in
  a*)
    {
      {
        read -r v
        trap 'echo "EXIT:$?:$x"' EXIT
        if (( $# == 0 )); then
          i=0
          while (( i < 2 )); do
            (( ++i ))
            x+=a
            (( n+=1 ))
            printf '<%s>\n' "6:$x"
            false
            if (( i > 1 )); then continue; fi
          done
        else
          echo "no:$x"
        fi
      } &>out <<<"in-$x"
      echo "fd:$?"
      cat out
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
