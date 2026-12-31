x=ab
for i in 1 2 3; do
  echo "iter:$?:$i"
  [[ $x = a* ]] && {
    {
      (
        (
          set -T
          trap 'echo "RETURN:$?:$x" >&2' RETURN
          (( n+=1 ))
          printf '%s\0' "62:$x:$v" >&2
          [[ $x = a* ]]
          trap - RETURN
        ) &
        wait
        echo "wait:$?"
      )
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  } || echo "fallback:$?"
  if (( i == 2 )); then break; fi
done
