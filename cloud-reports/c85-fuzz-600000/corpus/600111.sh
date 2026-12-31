x=ab
{
  read -r v
  v=$(
    for i in 1 2 3; do
      if [[ $x = b* ]]; then continue; fi
      (
        set -m
        (
          (( n+=1 ))
          printf '%s\0' "77:$x:$1:$#" >&2
          :
          exit "$?"
        ) &
        wait -f %+
        echo "wait:$?"
      )
      :
    done
  )
  echo "sub:$?:$v"
} 2>out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
echo "end:$?:$x"
