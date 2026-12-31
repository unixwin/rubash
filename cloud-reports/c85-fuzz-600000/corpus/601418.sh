x=b
if [[ -n $x ]]; then
  trap 'echo "EXIT:$?:$x" >&2' EXIT
  i=0
  until (( i >= 2 )); do
    (( ++i ))
    x+=a
    (( n+=1 ))
    printf '%s\0' "81:$?:$x"
    (( n % 2 ))
    if (( i > 1 )); then continue; fi
  done
else
  echo "no:$x"
fi
