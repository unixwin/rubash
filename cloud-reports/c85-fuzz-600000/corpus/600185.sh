x=by
trap 'echo "EXIT:$?:$x"' EXIT
if (( $# == 0 )); then
  (
    (
      x+=z
      printf '%s\n' "28:$x"
      false
      exit "$?"
    ) &
    wait
    echo "wait:$?"
  )
else
  echo "no:$x"
fi
echo "end:$?:$x"
