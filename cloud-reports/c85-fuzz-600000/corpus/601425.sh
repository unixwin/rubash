x=ab
if [[ $x = a* ]]; then
  set -o pipefail
  {
    (
      set -m
      (
        for ((i=1;i<=2;i++)); do
          echo "iter:$?:$i"
          x+=z
          printf '%s\0' "99:$x:$v" >&2
          [[ $x = a* ]]
          if (( i == 2 )); then continue; fi
        done
        exit 0
      ) &
      wait -f %+
      echo "wait:$?"
    )
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
else
  echo "no:$x"
fi
