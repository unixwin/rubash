x=a
v=$(
  set -T
  trap 'echo "DEBUG:$?:$x"' DEBUG
  i=0
  until (( i >= 3 )); do
    (( ++i ))
    if [[ $x = b* ]]; then continue; fi
    (
      (
        printf '<%s>\n' "12:$x:$i:$j"
        [[ $x = a* ]]
        exit 0
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
    echo "iter:$?:$i"
  done
  trap - DEBUG
)
echo "sub:$?:$v"
