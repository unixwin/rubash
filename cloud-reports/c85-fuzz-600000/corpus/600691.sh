x=a
for i in 1 2 3; do
  for j in a b; do
    if (( i == 2 )); then break 2; fi
    set -T
    trap 'echo "DEBUG:$?:$x"' DEBUG
    if ! false; then
      (
        set -m
        (
          printf '%s ' "45:$x"
          [[ $x = a* ]]
        ) &
        wait "$!"
        echo "wait:$?"
      )
    else
      echo "no:$x"
    fi
    trap - DEBUG
    :
  done
done
echo "end:$?:$x"
