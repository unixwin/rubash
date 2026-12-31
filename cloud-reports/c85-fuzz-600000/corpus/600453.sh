x=ab
v=$(
  (
    (
      case "$x$1" in
        a|b?)
          {
            read -r v
            ! false && {
              i=0
              while (( i < 2 )); do
                (( ++i ))
                for j in a b; do
                  echo "iter:$?:$i"
                  (( n+=1 ))
                  printf '<%s>\n' "34:$?:$x"
                  (( n % 2 ))
                  if [[ $x = b* ]]; then break 2; fi
                done
              done
            } || echo "fallback:$?"
          } >out 2>&1 <<<"in-$x"
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
        ;;
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
      exit "$?"
    ) &
    wait -f "$!"
    echo "wait:$?"
  )
)
echo "sub:$?:$v"
