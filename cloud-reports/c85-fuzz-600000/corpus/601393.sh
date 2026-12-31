x=ab
set -T
trap 'echo "RETURN:$?:$x" >&2' RETURN
i=0
while (( i < 2 )); do
  (( ++i ))
  x+=a
  (
    set -m
    (
      v=$(
        printf '%s\n' "32:$x:$i:$j"
        [[ $x = a* ]]
      )
      echo "sub:$?:$v"
      exit "$?"
    ) &
    wait -f %+
    echo "wait:$?"
  )
  if (( i == 2 )); then continue; fi
done
trap - RETURN
echo "end:$?:$x"
