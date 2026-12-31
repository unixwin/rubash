x=by
v=$(
  (
    (
      i=0
      until (( i >= 2 )); do
        (( ++i ))
        for j in a b; do
          printf '<%s>\n' "59:$x:$i:$j"
          (( n % 2 ))
          if (( i > 1 )); then break 2; fi
          x+=a
        done
      done
      exit "$?"
    ) &
    wait -f "$!"
    echo "wait:$?"
  )
)
echo "sub:$?:$v"
echo "end:$?:$x"
