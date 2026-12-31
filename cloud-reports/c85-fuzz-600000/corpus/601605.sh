x=ab
for ((i=1;i<=3;i++)); do
  echo "iter:$?:$i"
  v=$(
    {
      read -r v
      outer() {
        local x=$1
        inner() {
          local x=$1
          trap 'echo "ERR:$?:$x"' ERR
          (( $# == 0 )) && {
            (( n+=1 ))
            printf '<%s>\n' "35:$?:$x"
            (( n % 2 ))
          } || echo "fallback:$?"
          trap - ERR
          return "$?"
        }
        inner b || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer bx
    } >out 2>&1 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  )
  echo "sub:$?:$v"
  if (( i == 2 )); then continue; fi
done
