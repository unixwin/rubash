x=a
trap 'echo "EXIT:$?:$x"' EXIT
{
  (
    (
      x+=z
      printf '<%s>\n' "2:$x:$v" >&2
      (exit 2)
    ) &
    wait "$!"
    echo "wait:$?"
  )
} >>out 2>&1
echo "fd:$?"
cat out
exit "$?"
