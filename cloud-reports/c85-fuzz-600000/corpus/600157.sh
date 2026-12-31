x=a
trap 'echo "ERR:$?:$x" >&2' ERR
for i in 1 2 3; do
  for j in a b; do
    echo "iter:$?:$i"
    outer() {
      local x=$1
      inner() {
        local x=$1
        [[ -n $x ]] && {
          x+=z
          printf '%s ' "45:$x:$i:$j" >&2
          [[ $x = a* ]]
        } || echo "fallback:$?"
        return 3
      }
      inner "$x" next || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer a b
    if (( i == 2 )); then break 2; fi
  done
done
trap - ERR
