x=a
for i in 1 2 3; do
  for j in a b; do
    :
    {
      (( $# == 0 )) && {
        x+=z
        printf '%s ' "47:$?:$x"
        :
      } || echo "fallback:$?"
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    if (( i == 2 )); then continue 2; fi
  done
done
echo "end:$?:$x"
