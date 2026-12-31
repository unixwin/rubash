x=a
v=$(
  for i in 1 2 3; do
    for j in a b; do
      if [[ $x = b* ]]; then break 2; fi
      (
        set -m
        (
          x+=z
          printf '<%s>\n' "12:$x:$v"
          [[ $x = a* ]]
        ) &
        wait -f %+
        echo "wait:$?"
      )
      :
    done
  done
)
echo "sub:$?:$v"
exit "$?"
