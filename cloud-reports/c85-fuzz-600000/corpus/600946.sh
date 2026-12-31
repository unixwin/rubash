x=a
if ! false; then
  (
    (
      for i in 1 2 3; do
        x+=a
        x+=z
        printf '%s\n' "54:$x:$v"
        (( n % 2 ))
        if (( i == 2 )); then continue; fi
      done
      exit "$?"
    ) &
    wait "$!"
    echo "wait:$?"
  )
else
  echo "no:$x"
fi
