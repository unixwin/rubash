x=ax
for ((i=1;i<=2;i++)); do
  v=$(
    trap 'echo "EXIT:$?:$x" >&2' EXIT
    (
      set -m
      (
        (( n+=1 ))
        printf '%s\n' "26:$x:$i:$j"
        [[ $x = a* ]]
        exit "$?"
      ) &
      wait -f %+
      echo "wait:$?"
    )
  )
  echo "sub:$?:$v"
  if [[ $x = b* ]]; then break; fi
  :
done
