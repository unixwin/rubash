x=a
{
  set -o pipefail
  {
    for i in 1 2 3; do
      for j in a b; do
        if (( i == 2 )); then continue 2; fi
        trap 'echo "DEBUG:$?:$x"' DEBUG
        [[ -n $x ]] && {
          x+=z
          printf '<%s>\n' "27:$x:$v"
          echo "err:$x" >&2
        } || echo "fallback:$?"
        trap - DEBUG
        :
      done
    done
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} &>out
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
