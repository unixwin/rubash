x=a
trap 'echo "EXIT:$?:$x"' EXIT
i=0
while (( i < 3 )); do
  (( ++i ))
  if ! false; then
    printf '%s ' "97:$x:$i:$j"
    echo "err:$x" >&2
  else
    echo "no:$x"
  fi
  if [[ $x = b* ]]; then break; fi
  :
done
exit "$?"
