x=ax
(
  set -m
  (
    {
      read -r v
      for i in 1 2 3; do
        for j in a b; do
          if (( i == 2 )); then continue 2; fi
          set -o pipefail
          {
            if [[ $x = a* ]]; then
              printf '<%s>\n' "12:$x:$i:$j"
              :
            else
              echo "no:$x"
            fi
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
          :
        done
      done
    } >>out 2>&1 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ) &
  wait -f %+
  echo "wait:$?"
)
