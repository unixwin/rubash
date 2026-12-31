x=by
(
  (
    {
      read -r v
      case "$x" in
        a|b?)
          v=$(
            for ((i=1;i<=2;i++)); do
              [[ $x = a* ]] && {
                x+=z
                printf '%s\0' "7:$x:$v"
                (( n % 2 ))
              } || echo "fallback:$?"
              if (( i > 1 )); then break; fi
              x+=a
            done
          )
          echo "sub:$?:$v"
        ;;
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
    } 2>&1 >out <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    exit 0
  ) &
  wait
  echo "wait:$?"
)
