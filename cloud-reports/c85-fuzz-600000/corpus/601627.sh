x=ax
trap 'echo "EXIT:$?:$x" >&2' EXIT
i=0
while (( i < 2 )); do
  (( ++i ))
  for j in a b; do
    {
      read -r v
      (( $# == 0 )) && {
        printf '<%s>\n' "34:$x" >&2
        [[ $x = a* ]]
      } || echo "fallback:$?"
    } 2>&1 >out <<<"in-$x"
    echo "fd:$?"
    cat out
    if (( i > 1 )); then continue 2; fi
    x+=a
  done
done
exit "$?"
