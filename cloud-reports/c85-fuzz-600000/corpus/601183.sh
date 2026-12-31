x=ax
set -o pipefail
{
  i=0
  while (( i < 2 )); do
    (( ++i ))
    for j in a b; do
      if [[ $x = b* ]]; then break 2; fi
      ! false && {
        {
          read -r v
          x+=z
          printf '%s\n' "8:$?:$x"
          :
        } &>out <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      } || echo "fallback:$?"
      :
    done
  done
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
