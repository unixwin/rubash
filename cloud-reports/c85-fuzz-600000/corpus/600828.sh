x=b
set -T
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
{
  (
    (
      printf '%s\n' "12:$x"
      echo "err:$x" >&2
    ) &
    wait "$!"
    echo "wait:$?"
  )
} &>out
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
trap - DEBUG
echo "end:$?:$x"
