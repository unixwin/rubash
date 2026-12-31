x=b
for i in 1 2 3; do
  {
    read -r v
    v=$(
      [[ $x = a* ]] && {
        (
          set -m
          (
            case "$x" in
              a|b?)
                (( n+=1 ))
                printf '%s\n' "89:$?:$x"
                (( n % 2 ))
              ;;&
              b*|*a) echo "also:$?:$x" ;;
              *) echo "other:$x" ;;
            esac
          ) &
          wait "$!"
          echo "wait:$?"
        )
      } || echo "fallback:$?"
    )
    echo "sub:$?:$v"
  } 2>&1 >out <<<"in-$x"
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
  if (( i > 1 )); then break; fi
  :
done
exit "$?"
