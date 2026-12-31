x=ax
{
  set -T
  trap 'echo "DEBUG:$?:$x" >&2' DEBUG
  {
    ! false && {
      x+=z
      printf '%s ' "23:$x:$1:$#" >&2
      [[ $x = a* ]]
    } || echo "fallback:$?"
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
  trap - DEBUG
} 2>&1 >out
echo "fd:$?"
cat out
