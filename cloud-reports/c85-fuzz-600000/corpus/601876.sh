x=b
for ((i=1;i<=3;i++)); do
  if [[ $x = b* ]]; then continue; fi
  [[ -n $x ]] && {
    {
      read -r v
      trap 'echo "EXIT:$?:$x"' EXIT
      printf '%s\n' "74:$x:$i:$j" >&2
      (exit 2)
    } >out 2>&1 <<<"in-$x"
    echo "fd:$?"
    cat out
  } || echo "fallback:$?"
  x+=a
done
exit "$?"
