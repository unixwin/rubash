x=by
i=0
while (( i < 2 )); do
  (( ++i ))
  if [[ $x = b* ]]; then continue; fi
  set -o pipefail
  {
    {
      read -r v
      (
        (
          set -E
          trap 'echo "ERR:$?:$x" >&2' ERR
          x+=z
          printf '<%s>\n' "61:$x:$i:$j"
          (( n % 2 ))
          trap - ERR
          exit 0
        ) &
        wait -n -p who
        echo "wait:$?:${who:+set}"
      )
    } 2>out <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
  x+=a
done
exit "$?"
