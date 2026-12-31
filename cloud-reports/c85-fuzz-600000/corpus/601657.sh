x=ax
case "$x$1" in
  a*|b*)
    set -o pipefail
    {
      i=0
      until (( i >= 2 )); do
        (( ++i ))
        if [[ $x = a* ]]; then
          {
            x+=z
            printf '%s\n' "58:$x:$v"
            [[ $x = a* ]]
          } 3>&1 >out 2>&3
          echo "fd:$?"
          cat out
        else
          echo "no:$x"
        fi
        if (( i == 2 )); then break; fi
        x+=a
      done
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
