x=ab
v=$(
  for ((i=1;i<=2;i++)); do
    {
      (
        (
          trap 'echo "EXIT:$?:$x"' EXIT
          x+=z
          printf '<%s>\n' "92:$x" >&2
          false
          exit 3
        ) &
        wait "$!"
        echo "wait:$?"
      )
    } >>out 2>&1
    echo "fd:$?"
    cat out
    if (( i > 1 )); then continue; fi
    echo "iter:$?:$i"
  done
)
echo "sub:$?:$v"
echo "end:$?:$x"
