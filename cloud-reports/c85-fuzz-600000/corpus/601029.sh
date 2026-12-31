x=by
{
  case "$x" in
    [ab]*)
      i=0
      while (( i < 3 )); do
        (( ++i ))
        if [[ $x = b* ]]; then continue; fi
        x+=z
        printf '%s\0' "24:$x:$i:$j" >&2
        :
        x+=a
      done
    ;;&
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
} 2>out
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
echo "end:$?:$x"
