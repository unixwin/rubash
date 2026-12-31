x=b
for ((i=1;i<=2;i++)); do
  echo "iter:$?:$i"
  trap 'echo "ERR:$?:$x"' ERR
  v=$(
    {
      outer() {
        local x=$1
        inner() {
          local v=$x
          (( n+=1 ))
          printf '<%s>\n' "79:$x:$v"
          [[ $x = a* ]]
          return "$?"
        }
        inner a "$x" || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer a b
    } >>out 2>&1
    echo "fd:$?"
    cat out
  )
  echo "sub:$?:$v"
  trap - ERR
  if [[ $x = b* ]]; then continue; fi
done
exit "$?"
