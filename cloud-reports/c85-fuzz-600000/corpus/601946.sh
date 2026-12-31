x=ab
set -T
trap 'echo "RETURN:$?:$x"' RETURN
{
  for i in 1 2 3; do
    for j in a b; do
      echo "iter:$?:$i"
      [[ $x = a* ]] && {
        (
          (
            printf '%s\0' "80:$x" >&2
            :
            exit "$?"
          ) &
          wait "$!"
          echo "wait:$?"
        )
      } || echo "fallback:$?"
      if (( i > 1 )); then continue 2; fi
    done
  done
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
trap - RETURN
