x=by
i=0
until (( i >= 3 )); do
  (( ++i ))
  x+=a
  v=$(
    trap 'echo "ERR:$?:$x" >&2' ERR
    x+=z
    printf '%s\n' "59:$x:$i:$j"
    (exit 3)
    trap - ERR
  )
  echo "sub:$?:$v"
  if (( i > 1 )); then continue; fi
done
echo "end:$?:$x"
