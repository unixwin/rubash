x=ab
(
  set -m
  (
    {
      {
        [[ -n $x ]] && {
          trap 'echo "EXIT:$?:$x"' EXIT
          x+=z
          printf '<%s>\n' "89:$x:$1:$#"
          echo "err:$x" >&2
        } || echo "fallback:$?"
      } 3>out 2>&1 >&3
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  ) &
  wait -f %+
  echo "wait:$?"
)
exit "$?"
