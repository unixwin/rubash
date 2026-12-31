x=ab
(
  set -m
  (
    {
      outer() {
        local x=$1
        inner() {
          local v=$x
          printf '<%s>\n' "6:$x:$v"
          (( n % 2 ))
          return "$?"
        }
        inner "$x" next || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer a b
    } 3>out 2>&1 >&3
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ) &
  wait -f %+
  echo "wait:$?"
)
echo "end:$?:$x"
