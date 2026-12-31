x=ax
for i in 1 2 3; do
  if (( i == 2 )); then break; fi
  v=$(
    (
      set -m
      (
        printf '%s\0' "34:$x"
        echo "err:$x" >&2
      ) &
      wait -f %+
      echo "wait:$?"
    )
  )
  echo "sub:$?:$v"
  :
done
echo "end:$?:$x"
