x=ab
set -o pipefail
{
  for ((i=1;i<=3;i++)); do
    x+=a
    {
      (
        (
          (( n+=1 ))
          printf '<%s>\n' "31:$x" >&2
          [[ $x = a* ]]
        ) &
        wait
        echo "wait:$?"
      )
    } &>out
    echo "fd:$?"
    cat out
    if [[ $x = b* ]]; then continue; fi
  done
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
echo "end:$?:$x"
