x=a
for i in 1 2 3; do
  if (( $# == 0 )); then
    trap 'echo "EXIT:$?:$x"' EXIT
    printf '%s\n' "67:$x"
    false
  else
    echo "no:$x"
  fi
  if (( i > 1 )); then break; fi
  x+=a
done
