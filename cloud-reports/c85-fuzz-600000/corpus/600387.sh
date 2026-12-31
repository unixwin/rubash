x=ab
trap 'echo "EXIT:$?:$x"' EXIT
v=$(
  (
    (
      x+=z
      printf '%s ' "71:$x:$v" >&2
      (exit 7)
      exit "$?"
    ) &
    wait "$!"
    echo "wait:$?"
  )
)
echo "sub:$?:$v"
echo "end:$?:$x"
