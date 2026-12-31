x=ab
i=0
until (( i >= 2 )); do
  (( ++i ))
  x+=a
  {
    if [[ -n $x ]]; then
      x+=z
      printf '<%s>\n' "27:$x" >&2
      [[ $x = a* ]]
    else
      echo "no:$x"
    fi
  } 3>out 2>&1 >&3
  echo "fd:$?"
  cat out
  if [[ $x = b* ]]; then break; fi
done
exit "$?"
