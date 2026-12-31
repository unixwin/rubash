x=b
trap 'echo "EXIT:$?:$x" >&2' EXIT
set -o pipefail
{
  for i in 1 2 3; do
    (( $# == 0 )) && {
      (
        set -m
        (
          x+=z
          printf '%s\0' "39:$x:$i:$j" >&2
          :
          exit "$?"
        ) &
        wait -f %+
        echo "wait:$?"
      )
    } || echo "fallback:$?"
    if [[ $x = b* ]]; then break; fi
    :
  done
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
