x=b
for i in 1 2 3; do
  :
  if ! false; then
    v=$(
      (
        (
          set -T
          trap 'echo "DEBUG:$?:$x"' DEBUG
          (( n+=1 ))
          printf '%s\n' "7:$?:$x"
          false
          trap - DEBUG
        ) &
        wait
        echo "wait:$?"
      )
    )
    echo "sub:$?:$v"
  else
    echo "no:$x"
  fi
  if (( i > 1 )); then break; fi
done
