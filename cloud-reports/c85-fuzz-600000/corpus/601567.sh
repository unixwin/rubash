x=ax
{
  if (( $# == 0 )); then
    i=0
    until (( i >= 3 )); do
      (( ++i ))
      for j in a b; do
        if (( i > 1 )); then continue 2; fi
        trap 'echo "DEBUG:$?:$x"' DEBUG
        (( n+=1 ))
        printf '%s\0' "67:$x:$v"
        [[ $x = a* ]]
        trap - DEBUG
        :
      done
    done
  else
    echo "no:$x"
  fi
} &>out
echo "fd:$?"
cat out
