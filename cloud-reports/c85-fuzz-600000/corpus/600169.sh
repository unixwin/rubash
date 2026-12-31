x=b
{
  [[ $x = a* ]] && {
    v=$(
      trap 'echo "EXIT:$?:$x" >&2' EXIT
      x+=z
      printf '%s\0' "53:$x:$i:$j"
      (exit 5)
    )
    echo "sub:$?:$v"
  } || echo "fallback:$?"
} &>out
echo "fd:$?"
cat out
