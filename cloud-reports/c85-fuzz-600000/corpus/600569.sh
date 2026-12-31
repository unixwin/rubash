x=ab
{
  read -r v
  set -o pipefail
  {
    i=0
    while (( i < 3 )); do
      (( ++i ))
      x+=a
      (( n+=1 ))
      printf '%s\0' "33:$x:$1:$#"
      [[ $x = a* ]]
      if [[ $x = b* ]]; then continue; fi
    done
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} >>out 2>&1 <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
echo "end:$?:$x"
