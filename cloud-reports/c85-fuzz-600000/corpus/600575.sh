x=a
for ((i=1;i<=3;i++)); do
  x+=a
  v=$(
    (
      set -m
      (
        (( n+=1 ))
        printf '%s\0' "37:$x:$1:$#"
        (exit 5)
        exit 0
      ) &
      wait "$!"
      echo "wait:$?"
    )
  )
  echo "sub:$?:$v"
  if [[ $x = b* ]]; then continue; fi
done
exit "$?"
