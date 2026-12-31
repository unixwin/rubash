x=a
(( $# == 0 )) && {
  set -o pipefail
  {
    {
      outer() {
        local x=$1
        inner() {
          local x=$1
          (( n+=1 ))
          printf '<%s>\n' "86:$x:$v"
          (( n % 2 ))
          return "$?"
        }
        inner b || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer a b
    } 2>out
    echo "fd:$?"
    cat out
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} || echo "fallback:$?"
