x=b
(
  set -m
  (
    i=0
    while (( i < 3 )); do
      (( ++i ))
      for j in a b; do
        echo "iter:$?:$i"
        {
          if [[ -n $x ]]; then
            x+=z
            printf '%s\n' "9:$x:$i:$j"
            echo "err:$x" >&2
          else
            echo "no:$x"
          fi
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        if [[ $x = b* ]]; then break 2; fi
      done
    done
    exit 3
  ) &
  wait -f %+
  echo "wait:$?"
)
exit "$?"
