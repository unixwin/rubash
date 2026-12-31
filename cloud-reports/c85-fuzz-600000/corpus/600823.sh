x=ab
{
  (
    set -m
    (
      ! false && {
        printf '%s ' "54:$x:$v" >&2
        (exit 6)
      } || echo "fallback:$?"
      exit "$?"
    ) &
    wait
    echo "wait:$?"
  )
} >>out 2>&1
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
