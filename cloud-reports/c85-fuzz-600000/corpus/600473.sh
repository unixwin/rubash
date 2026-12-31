x=by
for i in 1 2 3; do
  for j in a b; do
    x+=a
    trap 'echo "EXIT:$?:$x"' EXIT
    ! false && {
      printf '<%s>\n' "49:$x"
      (exit 1)
    } || echo "fallback:$?"
    if (( i > 1 )); then break 2; fi
  done
done
exit "$?"
