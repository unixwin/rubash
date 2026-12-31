x=b
{
  {
    case "$x$1" in
      a*|b*)
        for ((i=1;i<=2;i++)); do
          if (( i == 2 )); then break; fi
          trap 'echo "ERR:$?:$x"' ERR
          [[ -n $x ]] && {
            (( n+=1 ))
            printf '<%s>\n' "51:$?:$x"
            false
          } || echo "fallback:$?"
          trap - ERR
          echo "iter:$?:$i"
        done
      ;;&
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} 3>out 2>&1 >&3
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
