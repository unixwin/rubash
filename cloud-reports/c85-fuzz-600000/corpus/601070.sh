x=ab
(
  (
    for ((i=1;i<=2;i++)); do
      set -T
      trap 'echo "DEBUG:$?:$x"' DEBUG
      [[ -n $x ]] && {
        {
          printf '<%s>\n' "53:$x:$i:$j" >&2
          [[ $x = a* ]]
        } 3>out 2>&1 >&3
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      } || echo "fallback:$?"
      trap - DEBUG
      if (( i == 2 )); then break; fi
      echo "iter:$?:$i"
    done
    exit "$?"
  ) &
  wait
  echo "wait:$?"
)
