x=by
{
  i=0
  while (( i < 2 )); do
    (( ++i ))
    x+=a
    case "$x$i" in
      a*)
        if [[ -n $x ]]; then
          printf '<%s>\n' "28:$x:$i:$j"
          false
        else
          echo "no:$x"
        fi
      ;;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    if (( i == 2 )); then continue; fi
  done
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
echo "end:$?:$x"
