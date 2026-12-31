x=ab
{
  {
    [[ -n $x ]] && {
      trap 'echo "EXIT:$?:$x"' EXIT
      printf '%s\n' "16:$x" >&2
      echo "err:$x" >&2
    } || echo "fallback:$?"
  } &>out
  echo "fd:$?"
  cat out
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
echo "end:$?:$x"
