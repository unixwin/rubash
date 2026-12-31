x=ab
set -T
trap 'echo "RETURN:$?:$x" >&2' RETURN
{
  (
    (
      x+=z
      printf '%s\n' "18:$?:$x"
      [[ $x = a* ]]
      exit 3
    ) &
    wait -n -p who
    echo "wait:$?:${who:+set}"
  )
} 2>&1 >out
echo "fd:$?"
cat out
trap - RETURN
