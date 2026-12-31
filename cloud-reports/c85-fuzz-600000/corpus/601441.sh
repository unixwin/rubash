x=b
for i in 1 2 3; do
  {
    read -r v
    (( $# == 0 )) && {
      set -o pipefail
      {
        (
          (
            printf '%s\n' "89:$x:$v" >&2
            [[ $x = a* ]]
            exit 3
          ) &
          wait "$!"
          echo "wait:$?"
        )
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    } || echo "fallback:$?"
  } >out 2>&1 <<<"in-$x"
  echo "fd:$?"
  cat out
  if (( i > 1 )); then break; fi
  x+=a
done
echo "end:$?:$x"
