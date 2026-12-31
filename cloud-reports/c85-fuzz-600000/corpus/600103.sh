x=b
{
  set -o pipefail
  {
    trap 'echo "EXIT:$?:$x"' EXIT
    outer() {
      local x=$1
      inner() {
        local x=$1
        x+=z
        printf '%s ' "67:$?:$x"
        echo "err:$x" >&2
      }
      inner "$x" next
      echo "fn:$?:$x"
    }
    outer ab "$x"
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} >out 2>&1
echo "fd:$?"
cat out
echo "end:$?:$x"
