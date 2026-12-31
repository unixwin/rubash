x=ax
{
  read -r v
  set -T
  trap 'echo "DEBUG:$?:$x"' DEBUG
  set -o pipefail
  {
    ! false && {
      printf '%s\0' "50:$x:$v"
      echo "err:$x" >&2
    } || echo "fallback:$?"
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
  trap - DEBUG
} >out 2>&1 <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
