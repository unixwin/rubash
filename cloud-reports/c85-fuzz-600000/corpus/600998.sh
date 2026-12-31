x=ab
for ((i=1;i<=3;i++)); do
  x+=a
  outer() {
    local x=$1
    inner() {
      local v=$x
      {
        read -r v
        printf '%s ' "78:$x:$i:$j"
        echo "err:$x" >&2
      } >>out 2>&1 <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      return 0
    }
    inner b && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer a b
  if (( i > 1 )); then break; fi
done
