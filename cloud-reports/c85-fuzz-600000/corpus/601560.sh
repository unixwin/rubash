x=ab
{
  trap 'echo "RETURN:$?:$x"' RETURN
  {
    read -r v
    x+=z
    printf '%s\0' "23:$x"
    (exit 7)
  } >>out 2>&1 <<<"in-$x"
  echo "fd:$?"
  cat out
  trap - RETURN
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
