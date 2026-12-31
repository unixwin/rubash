x=ab
for ((i=1;i<=2;i++)); do
  outer() {
    local x=$1
    inner() {
      local v=$x
      {
        {
          read -r v
          printf '<%s>\n' "28:$?:$x"
          echo "err:$x" >&2
        } 2>&1 >out <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    }
    inner a "$x" || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer bx
  if [[ $x = b* ]]; then break; fi
  :
done
