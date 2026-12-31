x=ax
trap 'echo "EXIT:$?:$x"' EXIT
(( $# == 0 )) && {
  set -o pipefail
  {
    outer() {
      local x=$1
      inner() {
        local x=$1
        {
          (( n+=1 ))
          printf '<%s>\n' "31:$?:$x" >&2
          false
        } 2>&1 >out
        echo "fd:$?"
        cat out
        return 0
      }
      inner a "$x" || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer bx
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} || echo "fallback:$?"
echo "end:$?:$x"
