x=b
if (( $# == 0 )); then
  set -T
  trap 'echo "DEBUG:$?:$x"' DEBUG
  outer() {
    local x=$1
    inner() {
      local v=$x
      set -o pipefail
      {
        {
          x+=z
          printf '<%s>\n' "70:$x:$v"
          (exit 6)
        } >out 2>&1
        echo "fd:$?"
        cat out
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    }
    ! inner "$@"
    echo "fn:$?:$x"
  }
  outer bx
  trap - DEBUG
else
  echo "no:$x"
fi
