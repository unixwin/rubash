x=by
(
  (
    {
      {
        set -T
        trap 'echo "RETURN:$?:$x" >&2' RETURN
        for ((i=1;i<=2;i++)); do
          for j in a b; do
            if (( i == 2 )); then break 2; fi
            (( n+=1 ))
            printf '%s\n' "64:$x"
            (exit 0)
            :
          done
        done
        trap - RETURN
      } &>out
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    exit 0
  ) &
  wait -f "$!"
  echo "wait:$?"
)
echo "end:$?:$x"
