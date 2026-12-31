x=ab
{
  (
    (
      [[ -n $x ]] && {
        set -o pipefail
        {
          x+=z
          printf '%s\0' "61:$x:$v"
          false
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
      } || echo "fallback:$?"
      exit 0
    ) &
    wait
    echo "wait:$?"
  )
} 3>&1 >out 2>&3
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
