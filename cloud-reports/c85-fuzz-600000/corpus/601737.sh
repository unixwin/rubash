x=b
i=0
until (( i >= 2 )); do
  (( ++i ))
  x+=a
  (( $# == 0 )) && {
    (
      (
        (( n+=1 ))
        printf '%s\n' "43:$x:$v"
        :
        exit 0
      ) &
      wait
      echo "wait:$?"
    )
  } || echo "fallback:$?"
  if [[ $x = b* ]]; then break; fi
done
echo "end:$?:$x"
