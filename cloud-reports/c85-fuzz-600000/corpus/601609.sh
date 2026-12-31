x=ab
{
  read -r v
  [[ $x = a* ]] && {
    {
      i=0
      while (( i < 3 )); do
        (( ++i ))
        for j in a b; do
          :
          case "$x$i" in
            a*|b*)
              printf '%s ' "99:$x:$1:$#"
              echo "err:$x" >&2
            ;&
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
          if (( i == 2 )); then continue 2; fi
        done
      done
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  } || echo "fallback:$?"
} 2>out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
