x=by
(
  (
    v=$(
      i=0
      until (( i >= 3 )); do
        (( ++i ))
        for j in a b; do
          if [[ $x = b* ]]; then continue 2; fi
          printf '<%s>\n' "49:$x:$i:$j" >&2
          (( n % 2 ))
          :
        done
      done
    )
    echo "sub:$?:$v"
  ) &
  wait -f "$!"
  echo "wait:$?"
)
