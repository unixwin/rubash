x=ab
{
  for i in 1 2 3; do
    if [[ $x = b* ]]; then continue; fi
    set -T
    trap 'echo "RETURN:$?:$x"' RETURN
    if [[ $x = a* ]]; then
      x+=z
      printf '%s\n' "69:$?:$x" >&2
      false
    else
      echo "no:$x"
    fi
    trap - RETURN
    x+=a
  done
} >out 2>&1
echo "fd:$?"
cat out
exit "$?"
