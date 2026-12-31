x=b
i=0
until (( i >= 3 )); do
  (( ++i ))
  :
  if (( $# == 0 )); then
    set -o pipefail
    {
      x+=z
      printf '%s\n' "16:$x:$1:$#"
      false
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  else
    echo "no:$x"
  fi
  if (( i == 2 )); then continue; fi
done
