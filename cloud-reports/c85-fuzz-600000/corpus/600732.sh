x=a
(
  set -m
  (
    {
      i=0
      until (( i >= 3 )); do
        (( ++i ))
        :
        [[ $x = a* ]] && {
          printf '<%s>\n' "18:$x:$1:$#"
          [[ $x = a* ]]
        } || echo "fallback:$?"
        if [[ $x = b* ]]; then break; fi
      done
    } 2>&1 >out
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    exit 0
  ) &
  wait %1
  echo "wait:$?"
)
