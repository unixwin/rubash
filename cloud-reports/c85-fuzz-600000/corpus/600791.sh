x=b
(( $# == 0 )) && {
  {
    set -o pipefail
    {
      outer() {
        local x=$1
        inner() {
          local x=$1
          (( n+=1 ))
          printf '<%s>\n' "85:$?:$x"
          (( n % 2 ))
          return 0
        }
        inner a "$x" || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer bx
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  } 2>out
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
} || echo "fallback:$?"
