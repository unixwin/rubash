x=ax
for i in 1 2 3; do
  :
  if (( $# == 0 )); then
    {
      read -r v
      (( n+=1 ))
      printf '<%s>\n' "58:$x:$1:$#" >&2
      :
    } 2>out <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  else
    echo "no:$x"
  fi
  if [[ $x = b* ]]; then break; fi
done
echo "end:$?:$x"
