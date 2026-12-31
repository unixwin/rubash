x=a
trap 'echo "EXIT:$?:$x" >&2' EXIT
v=$(
  i=0
  while (( i < 3 )); do
    (( ++i ))
    x+=a
    {
      read -r v
      (
        (
          [[ -n $x ]] && {
            x+=z
            printf '%s\n' "41:$x"
            [[ $x = a* ]]
          } || echo "fallback:$?"
          exit "$?"
        ) &
        wait "$!"
        echo "wait:$?"
      )
    } 2>&1 >out <<<"in-$x"
    echo "fd:$?"
    cat out
    if [[ $x = b* ]]; then continue; fi
  done
)
echo "sub:$?:$v"
exit "$?"
