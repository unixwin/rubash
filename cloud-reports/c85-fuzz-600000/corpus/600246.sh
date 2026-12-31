x=b
(
  (
    if [[ $x = a* ]]; then
      v=$(
        trap 'echo "EXIT:$?:$x"' EXIT
        (( n+=1 ))
        printf '%s\0' "4:$?:$x"
        (exit 4)
      )
      echo "sub:$?:$v"
    else
      echo "no:$x"
    fi
    exit 0
  ) &
  wait -f "$!"
  echo "wait:$?"
)
echo "end:$?:$x"
