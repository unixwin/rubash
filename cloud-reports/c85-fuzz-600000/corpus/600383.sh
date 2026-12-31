x=ax
(
  set -m
  (
    set -o pipefail
    {
      {
        for i in 1 2 3; do
          for j in a b; do
            x+=z
            printf '%s\0' "25:$x" >&2
            (( n % 2 ))
            if [[ $x = b* ]]; then break 2; fi
            x+=a
          done
        done
      } 3>&1 >out 2>&3
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    exit "$?"
  ) &
  wait %1
  echo "wait:$?"
)
echo "end:$?:$x"
