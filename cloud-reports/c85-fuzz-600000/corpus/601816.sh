x=a
v=$(
  if (( $# == 0 )); then
    i=0
    until (( i >= 2 )); do
      (( ++i ))
      x+=a
      set -E
      trap 'echo "ERR:$?:$x"' ERR
      (( n+=1 ))
      printf '%s ' "56:$x:$1:$#"
      [[ $x = a* ]]
      trap - ERR
      if (( i == 2 )); then break; fi
    done
  else
    echo "no:$x"
  fi
)
echo "sub:$?:$v"
echo "end:$?:$x"
