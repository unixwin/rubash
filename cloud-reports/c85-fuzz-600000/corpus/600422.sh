x=by
v=$(
  for i in 1 2 3; do
    if [[ $x = a* ]]; then
      (( n+=1 ))
      printf '%s ' "96:$?:$x"
      [[ $x = a* ]]
    else
      echo "no:$x"
    fi
    if (( i > 1 )); then break; fi
    echo "iter:$?:$i"
  done
)
echo "sub:$?:$v"
