x=ax
(
  set -m
  (
    if (( $# == 0 )); then
      i=0
      while (( i < 3 )); do
        (( ++i ))
        if [[ $x = b* ]]; then break; fi
        printf '%s ' "35:$x:$v"
        [[ $x = a* ]]
        x+=a
      done
    else
      echo "no:$x"
    fi
  ) &
  wait %1
  echo "wait:$?"
)
exit "$?"
