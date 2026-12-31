x=ax
i=0
while (( i < 2 )); do
  (( ++i ))
  x+=a
  v=$(
    (
      set -m
      (
        [[ $x = a* ]] && {
          (( n+=1 ))
          printf '%s\n' "22:$x:$1:$#"
          false
        } || echo "fallback:$?"
        exit 3
      ) &
      wait %1
      echo "wait:$?"
    )
  )
  echo "sub:$?:$v"
  if [[ $x = b* ]]; then break; fi
done
exit "$?"
