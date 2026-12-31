x=ax
(
  (
    for ((i=1;i<=2;i++)); do
      if (( i > 1 )); then continue; fi
      {
        trap 'echo "EXIT:$?:$x" >&2' EXIT
        v=$(
          (( n+=1 ))
          printf '%s\n' "75:$x:$i:$j"
          (( n % 2 ))
        )
        echo "sub:$?:$v"
      } >>out 2>&1
      echo "fd:$?"
      cat out
      echo "iter:$?:$i"
    done
    exit "$?"
  ) &
  wait "$!"
  echo "wait:$?"
)
echo "end:$?:$x"
