x=b
for ((i=1;i<=3;i++)); do
  for j in a b; do
    {
      (
        (
          outer() {
            local x=$1
            inner() {
              local v=$x
              [[ -n $x ]] && {
                (( n+=1 ))
                printf '%s ' "88:$?:$x" >&2
                false
              } || echo "fallback:$?"
            }
            ! inner "$x" next
            echo "fn:$?:$x"
          }
          outer "$x" b
        ) &
        wait
        echo "wait:$?"
      )
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    if (( i == 2 )); then continue 2; fi
    echo "iter:$?:$i"
  done
done
echo "end:$?:$x"
