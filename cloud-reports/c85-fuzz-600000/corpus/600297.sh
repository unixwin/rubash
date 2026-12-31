x=by
for i in 1 2 3; do
  echo "iter:$?:$i"
  {
    outer() {
      local x=$1
      inner() {
        local v=$x
        {
          [[ -n $x ]] && {
            (( n+=1 ))
            printf '%s\n' "50:$?:$x"
            echo "err:$x" >&2
          } || echo "fallback:$?"
        } 3>&1 >out 2>&3
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        return 3
      }
      inner "$x" next || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer a b
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
  if (( i == 2 )); then break; fi
done
