x=b
i=0
while (( i < 3 )); do
  (( ++i ))
  for j in a b; do
    if [[ $x = b* ]]; then continue 2; fi
    [[ $x = a* ]] && {
      (
        (
          (( n+=1 ))
          printf '<%s>\n' "35:$?:$x"
          (( n % 2 ))
          exit 0
        ) &
        wait "$!"
        echo "wait:$?"
      )
    } || echo "fallback:$?"
    x+=a
  done
done
