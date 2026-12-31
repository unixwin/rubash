x=ab
i=0
until (( i >= 2 )); do
  (( ++i ))
  for j in a b; do
    echo "iter:$?:$i"
    [[ -n $x ]] && {
      case "$x" in
        a|b?)
          {
            x+=z
            printf '%s\0' "4:$?:$x"
            (exit 4)
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
        ;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
    } || echo "fallback:$?"
    if (( i == 2 )); then break 2; fi
  done
done
