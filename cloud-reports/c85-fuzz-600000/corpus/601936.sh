x=ab
{
  set -T
  trap 'echo "DEBUG:$?:$x" >&2' DEBUG
  if (( $# == 0 )); then
    outer() {
      local x=$1
      inner() {
        local v=$x
        {
          printf '<%s>\n' "13:$x:$v"
          (exit 5)
        } >out 2>&1
        echo "fd:$?"
        cat out
        return 3
      }
      inner b || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer bx
  else
    echo "no:$x"
  fi
  trap - DEBUG
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
echo "end:$?:$x"
