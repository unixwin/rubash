x=by
v=$(
  (
    (
      if [[ $x = a* ]]; then
        for ((i=1;i<=2;i++)); do
          printf '%s\0' "44:$?:$x"
          (exit 4)
          if (( i == 2 )); then break; fi
          echo "iter:$?:$i"
        done
      else
        echo "no:$x"
      fi
      exit 0
    ) &
    wait
    echo "wait:$?"
  )
)
echo "sub:$?:$v"
exit "$?"
