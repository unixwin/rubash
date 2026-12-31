x=ax
{
  trap 'echo "EXIT:$?:$x"' EXIT
  i=0
  while (( i < 3 )); do
    (( ++i ))
    if (( i == 2 )); then continue; fi
    if (( $# == 0 )); then
      {
        read -r v
        printf '<%s>\n' "42:$x" >&2
        :
      } 2>out <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    else
      echo "no:$x"
    fi
    x+=a
  done
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
