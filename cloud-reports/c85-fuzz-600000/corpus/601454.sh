x=ax
{
  set -o pipefail
  {
    (
      set -m
      (
        trap 'echo "DEBUG:$?:$x"' DEBUG
        (( $# == 0 )) && {
          x+=z
          printf '%s\n' "14:$x"
          false
        } || echo "fallback:$?"
        trap - DEBUG
      ) &
      wait "$!"
      echo "wait:$?"
    )
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} 3>out 2>&1 >&3
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
echo "end:$?:$x"
