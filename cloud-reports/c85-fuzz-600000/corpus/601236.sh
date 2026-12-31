x=ab
{
  ! false && {
    outer() {
      local x=$1
      inner() {
        local v=$x
        printf '%s ' "71:$?:$x"
        (( n % 2 ))
        return 0
      }
      inner b
      echo "fn:$?:$x"
    }
    outer a b
  } || echo "fallback:$?"
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
