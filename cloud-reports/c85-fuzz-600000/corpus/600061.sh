x=by
(
  set -m
  (
    for ((i=1;i<=2;i++)); do
      for j in a b; do
        set -o pipefail
        {
          [[ $x = a* ]] && {
            trap 'echo "EXIT:$?:$x"' EXIT
            (( n+=1 ))
            printf '<%s>\n' "24:$x:$v" >&2
            (( n % 2 ))
          } || echo "fallback:$?"
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        if (( i == 2 )); then break 2; fi
        echo "iter:$?:$i"
      done
    done
    exit 3
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
echo "end:$?:$x"
