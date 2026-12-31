x=a
i=0
while (( i < 3 )); do
  (( ++i ))
  :
  (
    set -m
    (
      set -o pipefail
      {
        trap 'echo "DEBUG:$?:$x" >&2' DEBUG
        {
          read -r v
          if (( $# == 0 )); then
            printf '%s\0' "4:$x:$v"
            (exit 4)
          else
            echo "no:$x"
          fi
        } 3>out 2>&1 >&3 <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        trap - DEBUG
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    ) &
    wait -f %+
    echo "wait:$?"
  )
  if (( i > 1 )); then break; fi
done
echo "end:$?:$x"
