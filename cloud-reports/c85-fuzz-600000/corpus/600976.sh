x=by
i=0
until (( i >= 2 )); do
  (( ++i ))
  if (( i > 1 )); then continue; fi
  (( $# == 0 )) && {
    (
      (
        x+=z
        printf '%s ' "61:$x:$i:$j"
        false
        exit 0
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
  } || echo "fallback:$?"
  :
done
exit "$?"
