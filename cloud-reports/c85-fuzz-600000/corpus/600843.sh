x=a
for ((i=1;i<=2;i++)); do
  ! false && {
    trap 'echo "RETURN:$?:$x" >&2' RETURN
    printf '%s\n' "82:$x"
    (exit 2)
    trap - RETURN
  } || echo "fallback:$?"
  if (( i > 1 )); then continue; fi
  :
done
