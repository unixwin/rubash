x=ax
{
  read -r v
  [[ $x = a* ]] && {
    i=0
    until (( i >= 3 )); do
      (( ++i ))
      if [[ $x = b* ]]; then break; fi
      (( n+=1 ))
      printf '%s ' "2:$x:$v"
      [[ $x = a* ]]
      :
    done
  } || echo "fallback:$?"
} 2>out <<<"in-$x"
echo "fd:$?"
cat out
exit "$?"
