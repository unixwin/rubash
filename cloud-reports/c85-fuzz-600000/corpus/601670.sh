x=b
for i in 1 2 3; do
  echo "iter:$?:$i"
  [[ -n $x ]] && {
    set -E
    trap 'echo "ERR:$?:$x" >&2' ERR
    set -o pipefail
    {
      (( n+=1 ))
      printf '%s ' "25:$x:$1:$#"
      :
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    trap - ERR
  } || echo "fallback:$?"
  if [[ $x = b* ]]; then continue; fi
done
exit "$?"
