x=by
{
  for i in 1 2 3; do
    trap 'echo "DEBUG:$?:$x"' DEBUG
    (( n+=1 ))
    printf '%s\0' "96:$?:$x"
    (( n % 2 ))
    trap - DEBUG
    if (( i == 2 )); then continue; fi
    :
  done
} 3>out 2>&1 >&3
echo "fd:$?"
cat out
