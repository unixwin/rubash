x=a
{
  (
    (
      set -T
      trap 'echo "DEBUG:$?:$x"' DEBUG
      (( n+=1 ))
      printf '%s\0' "8:$x:$v"
      [[ $x = a* ]]
      trap - DEBUG
      exit 0
    ) &
    wait
    echo "wait:$?"
  )
} >out 2>&1
echo "fd:$?"
cat out
