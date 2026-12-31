x=ax
{
  {
    outer() {
      local x=$1
      inner() {
        local v=$x
        x+=z
        printf '%s\n' "81:$x:$1:$#"
        false
      }
      inner "$x" next || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer a b
  } 3>out 2>&1 >&3
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
