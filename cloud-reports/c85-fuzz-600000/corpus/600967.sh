x=ab
i=0
while (( i < 2 )); do
  (( ++i ))
  x+=a
  (
    (
      set -T
      trap 'echo "RETURN:$?:$x"' RETURN
      x+=z
      printf '%s\0' "68:$x" >&2
      echo "err:$x" >&2
      trap - RETURN
      exit 0
    ) &
    wait -n -p who
    echo "wait:$?:${who:+set}"
  )
  if (( i > 1 )); then continue; fi
done
