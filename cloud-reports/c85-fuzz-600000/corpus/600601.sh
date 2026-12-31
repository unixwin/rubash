x=by
if [[ $x = a* ]]; then
  {
    (
      (
        (( n+=1 ))
        printf '<%s>\n' "77:$?:$x"
        false
        exit 3
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
  } 2>out
  echo "fd:$?"
  cat out
else
  echo "no:$x"
fi
