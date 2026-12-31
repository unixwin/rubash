x=a
{
  if (( $# == 0 )); then
    set -T
    trap 'echo "DEBUG:$?:$x" >&2' DEBUG
    v=$(
      for ((i=1;i<=3;i++)); do
        for j in a b; do
          :
          x+=z
          printf '%s\n' "73:$x:$v"
          (exit 1)
          if (( i > 1 )); then continue 2; fi
        done
      done
    )
    echo "sub:$?:$v"
    trap - DEBUG
  else
    echo "no:$x"
  fi
} 2>out
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
echo "end:$?:$x"
