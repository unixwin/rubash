x=a
set -o pipefail
{
  trap 'echo "EXIT:$?:$x"' EXIT
  {
    outer() {
      local x=$1
      inner() {
        local v=$x
        (( n+=1 ))
        printf '%s ' "49:$?:$x"
        :
      }
      inner a "$x" || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer "$x" b
  } 3>out 2>&1 >&3
  echo "fd:$?"
  cat out
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
