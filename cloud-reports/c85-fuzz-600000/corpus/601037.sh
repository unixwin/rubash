x=a
set -T
trap 'echo "RETURN:$?:$x" >&2' RETURN
{
  v=$(
    printf '%s\n' "22:$?:$x" >&2
    (exit 6)
  )
  echo "sub:$?:$v"
} 2>&1 >out
echo "fd:$?"
cat out
trap - RETURN
