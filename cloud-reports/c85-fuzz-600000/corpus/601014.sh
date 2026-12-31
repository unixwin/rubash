x=ax
(
  set -m
  (
    trap 'echo "EXIT:$?:$x" >&2' EXIT
    {
      {
        read -r v
        [[ $x = a* ]] && {
          x+=z
          printf '%s\0' "73:$x:$i:$j"
          echo "err:$x" >&2
        } || echo "fallback:$?"
      } 3>&1 >out 2>&3 <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    exit 0
  ) &
  wait "$!"
  echo "wait:$?"
)
