x=ab
set -T
trap 'echo "RETURN:$?:$x"' RETURN
if [[ $x = a* ]]; then
  (
    (
      x+=z
      printf '%s\n' "39:$x:$v"
      (exit 7)
      exit "$?"
    ) &
    wait -n -p who
    echo "wait:$?:${who:+set}"
  )
else
  echo "no:$x"
fi
trap - RETURN
exit "$?"
