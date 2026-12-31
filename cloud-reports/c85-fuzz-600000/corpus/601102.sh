x=a
{
  (
    set -m
    (
      i=0
      until (( i >= 2 )); do
        (( ++i ))
        for j in a b; do
          :
          outer() {
            local x=$1
            inner() {
              local v=$x
              printf '<%s>\n' "41:$x:$i:$j"
              :
              return "$?"
            }
            inner "$x" next && echo "yes:$x"
            echo "fn:$?:$x"
          }
          outer "$x" b
          if (( i > 1 )); then break 2; fi
        done
      done
      exit 3
    ) &
    wait %1
    echo "wait:$?"
  )
} >>out 2>&1
echo "fd:$?"
cat out
echo "end:$?:$x"
