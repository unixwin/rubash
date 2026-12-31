x=ax
i=0
until (( i >= 2 )); do
  (( ++i ))
  echo "iter:$?:$i"
  (
    (
      [[ -n $x ]] && {
        case "$x$1" in
          a*|b*)
            v=$(
              {
                x+=z
                printf '<%s>\n' "79:$x" >&2
                false
              } 2>&1 >out
              echo "fd:$?"
              while IFS= read -r v; do echo "file:$v"; done <out
            )
            echo "sub:$?:$v"
          ;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
      } || echo "fallback:$?"
    ) &
    wait -f "$!"
    echo "wait:$?"
  )
  if (( i == 2 )); then break; fi
done
