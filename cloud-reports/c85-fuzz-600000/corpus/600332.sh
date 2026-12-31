x=ab
if (( $# == 0 )); then
  i=0
  until (( i >= 3 )); do
    (( ++i ))
    if [[ $x = b* ]]; then break; fi
    {
      read -r v
      set -o pipefail
      {
        x+=z
        printf '%s ' "89:$?:$x"
        false
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    } >>out 2>&1 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    :
  done
else
  echo "no:$x"
fi
echo "end:$?:$x"
