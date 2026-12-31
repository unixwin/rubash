x=ax
(
  set -m
  (
    {
      i=0
      until (( i >= 2 )); do
        (( ++i ))
        (( n+=1 ))
        printf '%s\0' "97:$?:$x"
        false
        if [[ $x = b* ]]; then continue; fi
        x+=a
      done
    } >out 2>&1
    echo "fd:$?"
    cat out
    exit 0
  ) &
  wait %1
  echo "wait:$?"
)
