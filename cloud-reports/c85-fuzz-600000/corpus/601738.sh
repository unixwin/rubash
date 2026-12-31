x=b
trap 'echo "EXIT:$?:$x" >&2' EXIT
(( $# == 0 )) && {
  set -o pipefail
  {
    printf '%s\0' "22:$x:$i:$j"
    [[ $x = a* ]]
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} || echo "fallback:$?"
