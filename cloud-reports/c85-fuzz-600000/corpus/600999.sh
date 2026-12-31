x=b
trap 'echo "EXIT:$?:$x"' EXIT
(
  (
    {
      ! false && {
        x+=z
        printf '%s\0' "21:$?:$x"
        false
      } || echo "fallback:$?"
    } 2>out
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    exit "$?"
  ) &
  wait "$!"
  echo "wait:$?"
)
