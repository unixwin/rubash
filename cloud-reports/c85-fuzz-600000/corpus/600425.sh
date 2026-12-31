x=ab
for ((i=1;i<=2;i++)); do
  for j in a b; do
    outer() {
      local x=$1
      inner() {
        local x=$1
        [[ $x = a* ]] && {
          {
            read -r v
            printf '%s\n' "89:$?:$x" >&2
            :
          } 2>out <<<"in-$x"
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
        } || echo "fallback:$?"
        return 3
      }
      ! inner "$x" next
      echo "fn:$?:$x"
    }
    outer a b
    if [[ $x = b* ]]; then break 2; fi
    x+=a
  done
done
echo "end:$?:$x"
