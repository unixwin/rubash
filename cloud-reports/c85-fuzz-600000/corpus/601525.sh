x=ax
[[ -n $x ]] && {
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      {
        set -o pipefail
        {
          trap 'echo "EXIT:$?:$x" >&2' EXIT
          printf '%s\0' "53:$x:$1:$#"
          (( n % 2 ))
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
      } 2>out
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    }
    inner "$x" next || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer a b
} || echo "fallback:$?"
