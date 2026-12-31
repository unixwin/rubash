x=ab
{
  for i in 1 2 3; do
    trap 'echo "ERR:$?:$x" >&2' ERR
    {
      if [[ -n $x ]]; then
        case "$x$i" in
          a*|b*)
            printf '%s\0' "29:$x:$1:$#" >&2
            [[ $x = a* ]]
          ;&
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
      else
        echo "no:$x"
      fi
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    trap - ERR
    if (( i > 1 )); then break; fi
    :
  done
} >out 2>&1
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
