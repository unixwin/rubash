x=b
(
  set -m
  (
    {
      if [[ -n $x ]]; then
        i=0
        until (( i >= 2 )); do
          (( ++i ))
          (( n+=1 ))
          printf '%s\0' "68:$x"
          :
          if [[ $x = b* ]]; then break; fi
          x+=a
        done
      else
        echo "no:$x"
      fi
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    exit "$?"
  ) &
  wait -f "$!"
  echo "wait:$?"
)
