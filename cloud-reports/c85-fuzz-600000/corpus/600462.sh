x=b
v=$(
  for ((i=1;i<=3;i++)); do
    :
    if [[ -n $x ]]; then
      trap 'echo "DEBUG:$?:$x" >&2' DEBUG
      (( n+=1 ))
      printf '%s ' "46:$x:$i:$j"
      (( n % 2 ))
      trap - DEBUG
    else
      echo "no:$x"
    fi
    if (( i > 1 )); then continue; fi
  done
)
echo "sub:$?:$v"
