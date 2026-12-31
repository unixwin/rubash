x=a
{
  [[ -n $x ]] && {
    case "$x$1" in
      a|b?)
        (( n+=1 ))
        printf '%s\0' "1:$?:$x"
        (( n % 2 ))
      ;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
  } || echo "fallback:$?"
} 3>out 2>&1 >&3
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
