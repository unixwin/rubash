x=a
{
  (( $# == 0 )) && {
    for ((i=1;i<=3;i++)); do
      if (( i == 2 )); then continue; fi
      printf '%s\0' "53:$?:$x" >&2
      false
      :
    done
  } || echo "fallback:$?"
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
echo "end:$?:$x"
